//! Function inlining.
//!
//! Replaces a direct call of a small function with a copy of the callee's
//! blocks, so the call costs no frame and the cleanup passes see the callee's
//! code in its caller's context.
//!
//! The copy is taken from the callee's own lowering
//! ([`crate::lower_package_local`]), never from its inlined form, so
//! reading a callee cannot depend on the caller's result however the two
//! call each other. Calls the copy exposes are inlined in turn from the same
//! pass, bounded by [`MAX_DEPTH`] and [`MAX_GROWTH`], and never a function
//! already being inlined at that point.
//!
//! Each copied block records the call it stands in for
//! ([`crate::InlineScope`]), which is how an error raised in it still
//! reports the callee's frame.
//!
//! A higher-order callee (one that invokes a function value) up to
//! [`MAX_HIGHER_ORDER_CALLEE_SIZE`] is also eligible when the call site passes
//! a closure this pass can inline, so the closure's body fuses into the
//! callee's loop.

use std::borrow::Cow;

use baml_base::SourceRoot;
use baml_bcu::mir::passes::{
    count_local_defs,
    inline::{
        Argument, Binding, Callable, KnownClosure, argument_local, bind_arguments, body_cost,
        callable_of, called_function, calls_a_value, loaded_type, read_through_captured_cell,
        substitute, substitutes,
    },
};
use baml_compiler2_hir::{
    item_data::{function_data, function_trace_hook},
    loc::{DeclRef, FunctionLoc},
};
use baml_type::normalize::TypeContext;
use rustc_hash::FxHashMap;

use super::{contract, devirtualize};
use crate::{
    BcuLookup, BcuModule, BcuResolver, BlockId, CellId, Constant, DeclRuntimeTy, FuncId,
    InlineCallee, InlineScope, InlineScopeId, Local, LocalDecl, MirFunction, MirFunctionBody,
    MirFunctionKind, ModuleInterner, Operand, OptLevel, Place, RuntimeTy, Rvalue, Statement,
    StatementKind, SyntheticKind, Terminator, TyTemplate, memory,
};

/// Per-package cache of foreign (stdlib) local `BcuModule`s and their
/// `BcuResolver`s, reused across all functions inlined during one package pass.
pub(crate) type ForeignResolvers<'db> =
    FxHashMap<SourceRoot, (&'db BcuModule, BcuResolver<'db, 'db>)>;

/// The largest callee copied into a caller, in statements plus terminators.
pub(crate) const MAX_CALLEE_SIZE: usize = 24;

/// The largest higher-order callee (one that calls a function value) copied
/// into a caller when the call site passes an inlineable closure.
pub(crate) const MAX_HIGHER_ORDER_CALLEE_SIZE: usize = 96;

/// How many calls deep a copy may sit: a callee's callee's callee, and so on.
pub(crate) const MAX_DEPTH: usize = 4;

/// The most one body may grow by, in statements plus terminators, across all
/// the calls inlined into it.
pub(crate) const MAX_GROWTH: usize = 400;

/// Inline eligible calls in `function` and in the lambdas lowered inside it.
/// `root` is the declared function all of them belong to. Returns whether
/// any body changed.
pub(crate) fn inline_function<'db>(
    interner: &mut ModuleInterner<'db>,
    local_module: &BcuModule,
    foreign_resolvers: &mut ForeignResolvers<'db>,
    root: FunctionLoc<'db>,
    callee: &InlineCallee,
    function: &mut MirFunction,
    opt: OptLevel,
) -> bool {
    let db = interner.db();
    // A traced function's entry calls its hook and waits on the result as a
    // call, and a pass-through function hands its trace to the call it
    // makes: their calls stay calls.
    if traced(db, root) {
        return false;
    }
    let mut changed = false;
    let MirFunction {
        kind,
        lambdas,
        arity,
        inline_scopes,
        ..
    } = function;
    if let MirFunctionKind::Bytecode(body) = kind {
        // A lambda's frame is its enclosing function's, so every body here
        // spells its frame's slots as `root`'s type parameters.
        let generics: Vec<DeclRuntimeTy> = crate::dispatch::frame_params(db, Some(root))
            .into_iter()
            .map(DeclRuntimeTy::TypeVar)
            .collect();
        changed |= inline_body(
            interner,
            local_module,
            foreign_resolvers,
            root,
            callee,
            body,
            inline_scopes,
            *arity,
            &generics,
            lambdas,
            opt,
        );
    }
    for (idx, lambda) in lambdas.iter_mut().enumerate() {
        let (kind, ordinal) = lambda
            .synthetic
            .unwrap_or((SyntheticKind::Lambda, u32::try_from(idx).unwrap_or(0)));
        let lambda_callee = InlineCallee::synthetic(callee.clone(), kind, ordinal);
        changed |= inline_function(
            interner,
            local_module,
            foreign_resolvers,
            root,
            &lambda_callee,
            lambda,
            opt,
        );
    }
    changed
}

/// Inline eligible calls in one body, whose closures are made from
/// `lambdas`. `generics` is the type each slot of the body's frame holds, as
/// the body's own local types spell it. Copied blocks are appended, so the
/// scan reaches the calls they contain.
#[allow(clippy::too_many_arguments)]
fn inline_body<'db>(
    interner: &mut ModuleInterner<'db>,
    local_module: &BcuModule,
    foreign_resolvers: &mut ForeignResolvers<'db>,
    root: FunctionLoc<'db>,
    current_callee: &InlineCallee,
    body: &mut MirFunctionBody,
    inline_scopes: &mut Vec<InlineScope>,
    arity: usize,
    generics: &[DeclRuntimeTy],
    lambdas: &[MirFunction],
    opt: OptLevel,
) -> bool {
    let db = interner.db();
    let frame = crate::dispatch::Frame::of(db, Some(root), root.file(db));
    let facts = baml_compiler2_hir_ty::facts::Facts::with_bounds(
        db,
        BcuLookup::root(interner),
        baml_compiler2_hir_ty::lower::function_generic_bounds(db, root),
    );
    let mut growth = 0;
    // A field read made direct changes the body without growing it.
    let mut changed = false;
    // A copied body can build the receiver of an interface call or field
    // read in a block the scan is already past, so the body is scanned
    // again after a scan that copied one in. Each such scan grows the body,
    // which `MAX_GROWTH` bounds.
    loop {
        let before = growth;
        let copied = scan(
            interner,
            local_module,
            foreign_resolvers,
            root,
            current_callee,
            &frame,
            &facts,
            body,
            inline_scopes,
            arity,
            generics,
            lambdas,
            opt,
            &mut growth,
            &mut changed,
        );
        if !copied || growth == before {
            break;
        }
    }
    changed || growth > 0
}

/// Go over every block of `body` once, the ones a copy appends included.
/// Returns whether any callee was copied in.
#[expect(
    clippy::too_many_arguments,
    reason = "the pass's whole state, threaded through one scan"
)]
fn scan<'db>(
    interner: &mut ModuleInterner<'db>,
    local_module: &BcuModule,
    foreign_resolvers: &mut ForeignResolvers<'db>,
    root: FunctionLoc<'db>,
    current_callee: &InlineCallee,
    frame: &crate::dispatch::Frame<'_>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'db>,
    body: &mut MirFunctionBody,
    inline_scopes: &mut Vec<InlineScope>,
    arity: usize,
    generics: &[DeclRuntimeTy],
    lambdas: &[MirFunction],
    opt: OptLevel,
    growth: &mut usize,
    changed: &mut bool,
) -> bool {
    let mut copied = false;
    let mut index = 0;
    while index < body.blocks.len() {
        let site = BlockId(index);
        *changed |= read_known_fields(interner, facts, body, arity, site, growth);
        // Copied code dispatches on the types the call site instantiated
        // its callee's type parameters at, which may decide the function;
        // naming it here, not only in the final rewrite, lets this pass
        // inline the direct call.
        crate::dispatch::resolve_block(interner, frame, body, site);
        // An interface call on a receiver of a known class is tried as the
        // direct call of what that class provides, and put back if the
        // callee turns out to keep its call.
        let dispatched = resolve_dispatch(interner, frame, body, arity, site, growth);
        let inlined = if let Some(callee) = callee_of(
            interner,
            local_module,
            foreign_resolvers,
            root,
            current_callee,
            body,
            inline_scopes,
            arity,
            site,
            generics,
            lambdas,
            opt,
        ) && *growth + callee.cost <= MAX_GROWTH
            && let Some(binding) = bind_arguments(
                callee.receiver.as_ref(),
                &callee.declared,
                callee.arity,
                &body.blocks[index],
            )
            && splice(
                interner,
                facts,
                body,
                inline_scopes,
                site,
                &callee,
                &binding,
            ) {
            *growth += callee.cost;
            true
        } else {
            false
        };
        if !inlined && let Some(dispatched) = dispatched {
            body.blocks[index].terminator = Some(dispatched);
        }
        copied |= inlined;
        index += 1;
    }
    copied
}

/// Replace the interface call ending `site` with a direct call of the
/// function it reaches, when the receiver's class is known there: the
/// dispatch decision for that class. Returns the interface call it replaced.
fn resolve_dispatch(
    interner: &mut ModuleInterner<'_>,
    frame: &crate::dispatch::Frame<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
    site: BlockId,
    growth: &mut usize,
) -> Option<Terminator> {
    let Some(Terminator::VirtualCall {
        iface,
        method,
        args,
        ntypeargs,
        self_arg,
        ..
    }) = body.blocks[site.0].terminator.clone()
    else {
        return None;
    };
    let at = (site, body.blocks[site.0].statements.len());
    let receiver = args.get(ntypeargs + self_arg)?;
    let class = devirtualize::class_of(body, arity, at, receiver, growth, MAX_GROWTH)?;
    let class_ty = devirtualize::class_ty(&class);
    let crate::dispatch::Decision::Direct(resolved) =
        crate::dispatch::decide_found_class(interner, frame.params(), &class_ty, &iface, &method)
    else {
        return None;
    };
    // Finding the class may have renamed the receiver, so the call is
    // rebuilt from the terminator as it is now.
    let call = body.blocks[site.0].terminator.clone()?;
    let Terminator::VirtualCall {
        args,
        ntypeargs,
        self_arg,
        ..
    } = &call
    else {
        unreachable!("finding a receiver's class leaves its call in place")
    };
    let receiver = args[ntypeargs + self_arg].clone();
    let direct =
        crate::dispatch::direct_call(interner, frame, body, site, &resolved, &call, receiver);
    body.blocks[site.0].terminator.replace(direct)
}

/// Turn each interface field read in `site` whose receiver's class is known
/// there into a read of the class field the interface field is linked to.
/// Returns whether any read was.
fn read_known_fields(
    interner: &ModuleInterner<'_>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
    site: BlockId,
    growth: &mut usize,
) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index < body.blocks[site.0].statements.len() {
        if let StatementKind::Assign {
            value:
                Rvalue::VirtualFieldAccess {
                    iface,
                    receiver,
                    field,
                    ..
                },
            ..
        } = &body.blocks[site.0].statements[index].kind
        {
            let (iface, receiver, field) = (iface.clone(), receiver.clone(), field.clone());
            if let Some(class) =
                devirtualize::class_of(body, arity, (site, index), &receiver, growth, MAX_GROWTH)
                // A slot read names its base's class, and only a class
                // without type arguments is spelled without a frame.
                && class.args.is_empty()
                && let Some(slot) = devirtualize::field_slot(interner, &class, &iface, &field)
            {
                let instance = Local(body.locals.len());
                body.locals.push(LocalDecl {
                    name: None,
                    ty: RuntimeTy::Class(class.class, Box::new([])),
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                });
                let statements = &mut body.blocks[site.0].statements;
                let span = statements[index].span;
                // Finding the class may have renamed the receiver, so it is
                // read again from the statement as it is now.
                let StatementKind::Assign {
                    value: value @ Rvalue::VirtualFieldAccess { .. },
                    ..
                } = &mut statements[index].kind
                else {
                    unreachable!("matched as an interface field read above")
                };
                let Rvalue::VirtualFieldAccess { receiver, .. } = value.clone() else {
                    unreachable!("matched as an interface field read above")
                };
                *value = Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(instance)),
                    field: slot,
                }));
                // The receiver is known to be of the class here.
                let receiver =
                    contract::move_into(interner, facts, body, &Place::Local(instance), receiver);
                body.blocks[site.0].statements.insert(
                    index,
                    Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(instance),
                            value: receiver,
                        },
                        span,
                    },
                );
                changed = true;
                index += 1;
            }
        }
        index += 1;
    }
    changed
}

/// Give every captured local that no closure captures any more a plain slot
/// again, in `function` and the lambdas lowered inside it: once the calls
/// through a closure are inlined and the closure itself is gone, its
/// captured variables are ordinary locals. Returns whether any was.
pub(crate) fn release_cells(function: &mut MirFunction) -> bool {
    let mut released = false;
    if let MirFunctionKind::Bytecode(body) = &mut function.kind {
        released |= baml_bcu::mir::passes::cleanup::release_body_cells(body);
    }
    for lambda in &mut function.lambdas {
        released |= release_cells(lambda);
    }
    released
}

/// The body of a candidate callee, kept un-remapped until `splice` commits
/// so rejected inlines never mutate the caller's `ModuleInterner`.
enum CalleeBody<'a, 'db> {
    /// Local function or closure: IDs are already in the caller's `ModuleInterner`.
    Local(&'a MirFunctionBody),
    /// Foreign (stdlib) function: IDs remain in `resolver`'s space until committed.
    Foreign {
        body: &'a MirFunctionBody,
        resolver: &'a BcuResolver<'db, 'db>,
    },
}

impl<'a> CalleeBody<'a, '_> {
    fn mir_body(&self) -> &'a MirFunctionBody {
        match self {
            Self::Local(body) | Self::Foreign { body, .. } => body,
        }
    }
}

/// Identity of a candidate callee, deferring `intern_func` for declared
/// functions until `splice` commits.
enum PendingIdentity<'db> {
    Ready(InlineCallee),
    Declared(FunctionLoc<'db>),
}

impl<'db> PendingIdentity<'db> {
    fn matches_callee(
        &self,
        lookup: &(impl BcuLookup<'db> + ?Sized),
        other: &InlineCallee,
    ) -> bool {
        match self {
            Self::Ready(id) => id == other,
            Self::Declared(func_loc) => matches!(
                other,
                InlineCallee::Func(id)
                    if lookup.resolve_function_ref(*id) == Some(DeclRef::Source(*func_loc))
            ),
        }
    }

    fn matches_root(&self, root: FunctionLoc<'db>, root_func_id: Option<crate::FuncId>) -> bool {
        match self {
            Self::Ready(id) => root_func_id.is_some_and(|rid| *id == InlineCallee::Func(rid)),
            Self::Declared(func_loc) => *func_loc == root,
        }
    }

    fn materialize(&self, interner: &mut ModuleInterner<'db>) -> InlineCallee {
        match self {
            Self::Ready(id) => id.clone(),
            Self::Declared(func_loc) => {
                InlineCallee::Func(interner.intern_func(DeclRef::Source(*func_loc)))
            }
        }
    }
}

/// A callee whose body may replace one particular call.
struct Callee<'a, 'db> {
    identity: PendingIdentity<'db>,
    body: CalleeBody<'a, 'db>,
    /// Any inline scopes already present in `body` (e.g. from BEP-105 Step-1
    /// mandatory `inline function` expansion).
    inline_scopes: &'a [InlineScope],
    arity: usize,
    /// The value slots the callee's parameters read.
    declared: baml_type::CallLayout,
    /// The type each of its frame's type-argument slots holds at this call,
    /// where the call names one that is known where it is written.
    frame: Vec<Option<TyTemplate>>,
    /// The type parameters its local types may name, in its frame's slot
    /// order. `None` for a closure, whose frame is its caller's: its local
    /// types already read as the caller's do.
    type_params: Option<Vec<baml_type::ParamTy>>,
    /// The type each of those slots holds at this call, as the caller's
    /// local types spell it (in `DeclName` space), where the call names one.
    /// Wider than `frame`: a type the caller's own frame decides is named here.
    type_args: Vec<Option<DeclRuntimeTy>>,
    /// Whether the body reads its frame's type arguments.
    reads_frame_types: bool,
    /// For a closure, the cell behind each of its captures, as the body the
    /// closure was made in names it.
    cells: Vec<CellId>,
    /// For a bound method, the receiver it was bound to, which the call
    /// passes ahead of its own arguments.
    receiver: Option<Operand>,
    /// Its size in statements plus terminators.
    cost: usize,
}

/// The callee of the call ending `site`, when that call may be inlined.
///
/// Takes `&ModuleInterner` (read-only) so rejected candidates can never leak
/// dead files, dependencies, types, globals, or functions into `BcuModule`.
#[allow(clippy::too_many_arguments)]
fn callee_of<'a, 'db>(
    interner: &ModuleInterner<'db>,
    local_module: &'a BcuModule,
    foreign_resolvers: &'a mut ForeignResolvers<'db>,
    root: FunctionLoc<'db>,
    current_callee: &InlineCallee,
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
    site: BlockId,
    generics: &[DeclRuntimeTy],
    lambdas: &'a [MirFunction],
    opt: OptLevel,
) -> Option<Callee<'a, 'db>> {
    let db = interner.db();
    let block = &body.blocks[site.0];
    let (callee, args, ntypeargs) = match &block.terminator {
        Some(Terminator::Call {
            has_trace: false,
            callee,
            args,
            ntypeargs,
            ..
        }) => (callee, args, ntypeargs),
        Some(Terminator::CallValue {
            has_trace: false,
            callee,
            args,
            ..
        }) => (callee, args, &0),
        _ => return None,
    };
    let package = root.file(db).source_root(db);
    let root_func_id = interner.local_func_id(root);
    let scope = Scope { package, opt };
    let callee = match callee {
        Operand::Constant(Constant::Function(func_id)) => {
            let function = source_function(interner, *func_id)?;
            let type_arguments = args[..*ntypeargs]
                .iter()
                .map(|argument| type_argument(interner, body, arity, site, argument, generics))
                .collect();
            let passed = &args[*ntypeargs..];
            declared_callee(
                interner,
                local_module,
                foreign_resolvers,
                &scope,
                function,
                type_arguments,
                || {
                    passes_a_closure_to_inline(
                        interner,
                        current_callee,
                        body,
                        arity,
                        site,
                        lambdas,
                        passed,
                    )
                },
            )?
        }
        Operand::Constant(Constant::GenericFunction { func, type_args }) if *ntypeargs == 0 => {
            let function = source_function(interner, *func)?;
            let type_arguments = TypeArgument::all_concrete(interner, type_args);
            declared_callee(
                interner,
                local_module,
                foreign_resolvers,
                &scope,
                function,
                type_arguments,
                || {
                    passes_a_closure_to_inline(
                        interner,
                        current_callee,
                        body,
                        arity,
                        site,
                        lambdas,
                        args,
                    )
                },
            )?
        }
        Operand::Copy(Place::Local(value)) | Operand::Move(Place::Local(value))
            if *ntypeargs == 0 =>
        {
            match callable_in(body, arity, site, *value)? {
                Callable::Closure(closure) => {
                    closure_callee(interner, current_callee, &lambdas[closure.lambda], closure)?
                }
                Callable::Function(func_id, type_args) => declared_callee(
                    interner,
                    local_module,
                    foreign_resolvers,
                    &scope,
                    source_function(interner, func_id)?,
                    TypeArgument::all_concrete(interner, &type_args),
                    || {
                        passes_a_closure_to_inline(
                            interner,
                            current_callee,
                            body,
                            arity,
                            site,
                            lambdas,
                            args,
                        )
                    },
                )?,
                Callable::BoundMethod(func_id, receiver) => Callee {
                    receiver: Some(receiver),
                    ..declared_callee(
                        interner,
                        local_module,
                        foreign_resolvers,
                        &scope,
                        source_function(interner, func_id)?,
                        Vec::new(),
                        || false,
                    )?
                },
            }
        }
        _ => return None,
    };
    // A function calling itself, directly or through the calls already
    // inlined here, would be copied without end.
    let chain = || {
        block
            .inline
            .into_iter()
            .flat_map(|id| crate::inline_scope_chain(inline_scopes, id))
    };
    let calls_root = callee.identity.matches_root(root, root_func_id);
    if calls_root
        || callee.identity.matches_callee(interner, current_callee)
        || chain().any(|scope| callee.identity.matches_callee(interner, &scope.callee))
        || chain().count() >= MAX_DEPTH
    {
        return None;
    }
    // Every type the body reads from its frame must come out whole.
    (!callee.reads_frame_types || substitutes(callee.body.mir_body(), &callee.frame))
        .then_some(callee)
}

/// The body a call is written in, as choosing its callee reads it.
struct Scope {
    package: baml_base::SourceRoot,
    opt: OptLevel,
}

struct TypeArgument {
    /// Template over the caller's frame, when its referenced frame slots are
    /// not rebound between the `LoadType` and the call site.
    template: Option<TyTemplate>,
    ty: DeclRuntimeTy,
}

impl TypeArgument {
    fn concrete<'db>(lookup: &(impl BcuLookup<'db> + ?Sized), ty: crate::RealizedTy) -> Self {
        let decl_ty = lookup.resolve_runtime_ty(&RuntimeTy::from(ty.clone()));
        Self {
            template: Some(TyTemplate::from(ty)),
            ty: decl_ty,
        }
    }

    fn all_concrete<'db>(
        lookup: &(impl BcuLookup<'db> + ?Sized),
        types: &[crate::RealizedTy],
    ) -> Vec<Option<Self>> {
        types
            .iter()
            .map(|ty| Some(Self::concrete(lookup, ty.clone())))
            .collect()
    }
}

/// Whether one of the values the call ending `site` passes is a closure
/// made in this body that a call through it would inline.
fn passes_a_closure_to_inline<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    current_callee: &InlineCallee,
    body: &MirFunctionBody,
    arity: usize,
    site: BlockId,
    lambdas: &[MirFunction],
    passed: &[Operand],
) -> bool {
    passed.iter().any(|argument| {
        let (Operand::Copy(Place::Local(value)) | Operand::Move(Place::Local(value))) = argument
        else {
            return false;
        };
        let Some(Callable::Closure(closure)) = callable_in(body, arity, site, *value) else {
            return false;
        };
        closure_callee(lookup, current_callee, &lambdas[closure.lambda], closure).is_some()
    })
}

/// A declared function as the callee of a call that fills its frame's
/// type-argument slots with `type_arguments`: each a template over the
/// caller's frame, where the call names one.
fn declared_callee<'a, 'db>(
    interner: &ModuleInterner<'db>,
    local_module: &'a BcuModule,
    foreign_resolvers: &'a mut ForeignResolvers<'db>,
    scope: &Scope,
    function: FunctionLoc<'db>,
    type_arguments: Vec<Option<TypeArgument>>,
    passes_a_closure: impl FnOnce() -> bool,
) -> Option<Callee<'a, 'db>> {
    let db = interner.db();
    let Scope { package, opt } = *scope;
    let callee_package = function.file(db).source_root(db);
    // A package's code must not depend on the bodies of another package:
    // its cached output is keyed by its own sources and its dependencies'
    // interfaces. The standard library is part of the compiler build, which
    // is in every key. With hot swapping on, a save can replace any user
    // function, so only the standard library's bodies are copied.
    if !crate::escape::can_summarize(db, package, function) {
        return None;
    }
    // What its declared hook does, if it has one, is in its body, which
    // `body_cost` reads.
    if keeps_frame_for_trace(db, function)
        || !baml_compiler2_hir::item_data::function_has_body(db, function)
    {
        return None;
    }

    let (body, callee_inline_scopes, arity, declared, cost, reads_frame_types) = if callee_package
        == package
    {
        let func_id = interner.local_func_id(function)?;
        let mir = &local_module.funcs.get_local(func_id)?.body;
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            return None;
        };
        if !mir.lambdas.is_empty() || body.locals.iter().any(|local| local.is_captured) {
            return None;
        }
        let (size, reads_frame_types) = callee_cost(interner, Some(function), body)?;
        let fits = size <= MAX_CALLEE_SIZE
            || (size <= MAX_HIGHER_ORDER_CALLEE_SIZE && calls_a_value(body) && passes_a_closure());
        if !fits {
            return None;
        }
        (
            CalleeBody::Local(body),
            mir.inline_scopes.as_slice(),
            mir.arity,
            mir.layout.clone(),
            size,
            reads_frame_types,
        )
    } else {
        let entry = match foreign_resolvers.entry(callee_package) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let foreign_module = crate::lower_package_local(db, callee_package, opt)
                    .as_ref()
                    .ok()?;
                let resolver = BcuResolver::new(db, callee_package, foreign_module).ok()?;
                slot.insert((foreign_module.as_ref(), resolver))
            }
        };
        let (foreign_module, resolver): (&'db BcuModule, &'a BcuResolver<'db, 'db>) =
            (entry.0, &entry.1);
        let foreign_func_id = crate::func_id_for_function(db, callee_package, function)?;
        let foreign_mir = &foreign_module.funcs.get_local(foreign_func_id)?.body;
        let MirFunctionKind::Bytecode(foreign_body) = &foreign_mir.kind else {
            return None;
        };
        if !foreign_mir.lambdas.is_empty()
            || foreign_body.locals.iter().any(|local| local.is_captured)
        {
            return None;
        }
        let (size, reads_frame_types) = callee_cost(resolver, Some(function), foreign_body)?;
        let fits = size <= MAX_CALLEE_SIZE
            || (size <= MAX_HIGHER_ORDER_CALLEE_SIZE
                && calls_a_value(foreign_body)
                && passes_a_closure());
        if !fits {
            return None;
        }
        (
            CalleeBody::Foreign {
                body: foreign_body,
                resolver,
            },
            foreign_mir.inline_scopes.as_slice(),
            foreign_mir.arity,
            foreign_mir.layout.clone(),
            size,
            reads_frame_types,
        )
    };

    Some(Callee {
        identity: PendingIdentity::Declared(function),
        body,
        inline_scopes: callee_inline_scopes,
        arity,
        declared,
        type_params: Some(crate::dispatch::frame_params(db, Some(function))),
        type_args: type_arguments
            .iter()
            .map(|argument| argument.as_ref().map(|argument| argument.ty.clone()))
            .collect(),
        // A copied statement runs in the caller's frame, where each template
        // in `frame` is already expressed over the caller's frame.
        frame: type_arguments
            .into_iter()
            .map(|argument| argument.and_then(|argument| argument.template))
            .collect(),
        reads_frame_types,
        cells: Vec::new(),
        receiver: None,
        cost,
    })
}

/// A lambda of the body being compiled as the callee of a call through a
/// closure known to be made from it.
fn closure_callee<'a, 'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    current_callee: &InlineCallee,
    lambda: &'a MirFunction,
    closure: KnownClosure,
) -> Option<Callee<'a, 'db>> {
    let MirFunctionKind::Bytecode(body) = &lambda.kind else {
        return None;
    };
    if !lambda.lambdas.is_empty() || body.locals.iter().any(|local| local.is_captured) {
        return None;
    }
    let (cost, reads_frame_types) = callee_cost(lookup, None, body)?;
    // Its frame is the type arguments captured where it was made, which the
    // enclosing frame may have rebound since.
    if cost > MAX_CALLEE_SIZE || reads_frame_types {
        return None;
    }
    let (kind, ordinal) = lambda.synthetic.unwrap_or((
        SyntheticKind::Lambda,
        u32::try_from(closure.lambda).unwrap_or(0),
    ));
    Some(Callee {
        identity: PendingIdentity::Ready(InlineCallee::synthetic(
            current_callee.clone(),
            kind,
            ordinal,
        )),
        body: CalleeBody::Local(body),
        inline_scopes: &lambda.inline_scopes,
        arity: lambda.arity,
        declared: lambda.layout.clone(),
        frame: Vec::new(),
        type_params: None,
        type_args: Vec::new(),
        reads_frame_types,
        cells: closure.cells,
        receiver: None,
        cost,
    })
}

/// The type a call passes in `argument`, as a template over the caller's
/// frame, when the call site says ([`loaded_type`]).
fn type_argument<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    site: BlockId,
    argument: &Operand,
    generics: &[DeclRuntimeTy],
) -> Option<TypeArgument> {
    let loaded = loaded_type(body, &count_local_defs(body), arity, site, argument)?;
    let template = loaded.template;
    // A copied load can have its template concretized by a prior inline. In
    // that case, the template is authoritative.
    let ty = match loaded.scoped_ty {
        Some(ty) if !template.is_fully_concrete() => lookup.resolve_runtime_ty(ty),
        _ => lookup
            .resolve_template(template)
            .substitute_symbolic(generics),
    };
    Some(TypeArgument {
        template: loaded.holds_at_call.then(|| template.clone()),
        ty,
    })
}

/// [`callable_of`], counting definitions only when `value` is not a parameter:
/// calls through a parameter are the common case.
fn callable_in(
    body: &MirFunctionBody,
    arity: usize,
    site: BlockId,
    value: Local,
) -> Option<Callable> {
    if value.0 <= arity {
        return None;
    }
    callable_of(body, &count_local_defs(body), arity, site, value)
}

/// The function `func_id` names, when it is declared in source.
fn source_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    func_id: FuncId,
) -> Option<FunctionLoc<'db>> {
    match lookup.resolve_function_ref(func_id)? {
        DeclRef::Source(function) => Some(function),
        DeclRef::External(_) => None,
    }
}

/// [`body_cost`] of `function`'s body, or of a lambda's for `None`.
fn callee_cost<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    function: Option<FunctionLoc<'db>>,
    body: &MirFunctionBody,
) -> Option<(usize, bool)> {
    body_cost(body, |terminator| {
        super::calls_io_function(lookup, terminator)
            || function.is_some()
                && called_function(terminator).and_then(|callee| source_function(lookup, callee))
                    == function
    })
}

/// Whether the call path does something for `function` beyond running it:
/// its declared hook, a trace passed through it, or a model call's usage.
/// Such a function keeps its own frame and its own calls.
pub(crate) fn traced<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function_trace_hook(db, function).is_some() || keeps_frame_for_trace(db, function)
}

/// Whether tracing needs `function`'s own frame whatever its declared hook.
fn keeps_frame_for_trace<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function_data(db, function).metadata.trace_passthrough
        || crate::lower::is_model_invoke(db, function)
}

/// Replace the call ending `site` with a copy of the callee's body, unless
/// a callee local's type names a type parameter the call does not give;
/// returns whether it did.
fn splice<'db>(
    interner: &mut ModuleInterner<'db>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'db>,
    body: &mut MirFunctionBody,
    inline_scopes: &mut Vec<InlineScope>,
    site: BlockId,
    callee: &Callee<'_, 'db>,
    binding: &Binding,
) -> bool {
    let raw_callee_body: &MirFunctionBody = callee.body.mir_body();
    let call_block = &body.blocks[site.0];
    let Some(
        Terminator::Call {
            destination,
            target,
            ..
        }
        | Terminator::CallValue {
            destination,
            target,
            ..
        },
    ) = call_block.terminator.clone()
    else {
        unreachable!("an inlined site ends in a call")
    };
    let call_span = call_block.terminator_span;
    let (unwind, handling, shielded) =
        (call_block.unwind, call_block.handling, call_block.shielded);
    let parent_inline = call_block.inline;

    // All eligibility checks run BEFORE mutating `interner`, so a rejected
    // splice leaves the caller's `BcuModule` import tables completely untouched.
    let callee_defs = super::count_local_defs(raw_callee_body);
    let Some(local_decl_types) = (match &callee.body {
        CalleeBody::Local(cb) => local_types_in_caller(
            interner,
            interner,
            facts,
            body,
            cb,
            callee.type_params.as_deref(),
            &callee.type_args,
            binding
                .parameters
                .first()
                .and_then(|receiver| receiver.operand.as_ref()),
        ),
        CalleeBody::Foreign { body: cb, resolver } => local_types_in_caller(
            interner,
            *resolver,
            facts,
            body,
            cb,
            callee.type_params.as_deref(),
            &callee.type_args,
            binding
                .parameters
                .first()
                .and_then(|receiver| receiver.operand.as_ref()),
        ),
    }) else {
        return false;
    };
    // An argument goes into its parameter, and the result into the call's
    // destination, by a copy, a `widen` or a `narrow`. Types neither of which
    // contains the other (a parameter instantiated at a type the argument is
    // not of, such as a type argument the caller can only spell `unknown`)
    // keep the call.
    let declared = body.declared();
    let widens_or_keeps = |from: Option<DeclRuntimeTy>, to: &DeclRuntimeTy| {
        use baml_type::normalize::TypeContext;
        match from {
            Some(from) if !matches!(from, DeclRuntimeTy::Unknown) => {
                !matches!(
                    contract::type_change(
                        interner,
                        facts,
                        Operand::copy_local(Local(0)),
                        &from,
                        to,
                    ),
                    Rvalue::Narrow(_)
                ) || facts.is_subtype(&baml_type::Ty::from(to), &baml_type::Ty::from(&from))
            }
            _ => true,
        }
    };
    let arguments_fit = binding
        .parameters
        .iter()
        .enumerate()
        .all(|(index, argument)| {
            // A constant goes into any parameter the checker let it reach,
            // as it is or by a `widen`.
            argument.operand.as_ref().is_none_or(|operand| {
                matches!(operand, Operand::Constant(_))
                    || widens_or_keeps(
                        crate::dispatch::operand_ty(interner, declared, operand),
                        &local_decl_types[index + 1],
                    )
            })
        });
    let result_fits = widens_or_keeps(
        Some(local_decl_types[0].clone()),
        &crate::dispatch::place_ty(interner, declared, &destination)
            .unwrap_or_else(|| local_decl_types[0].clone()),
    );
    if !arguments_fit || !result_fits {
        return false;
    }

    // Point of no return: the inline is committed, so remap any foreign body
    // and materialize the callee identity into the caller's `ModuleInterner`.
    let (callee_body, remapped_nested_scopes): (Cow<'_, MirFunctionBody>, Cow<'_, [InlineScope]>) =
        match &callee.body {
            CalleeBody::Local(cb) => (Cow::Borrowed(cb), Cow::Borrowed(callee.inline_scopes)),
            CalleeBody::Foreign { body: cb, resolver } => (
                Cow::Owned(crate::bcu::remap_mir_body(cb, resolver, interner)),
                Cow::Owned(crate::bcu::remap_inline_scopes(
                    callee.inline_scopes,
                    resolver,
                    interner,
                )),
            ),
        };
    let callee_identity = callee.identity.materialize(interner);

    let local_types: Vec<RuntimeTy> = local_decl_types
        .iter()
        .map(|ty| interner.intern_runtime_ty(ty))
        .collect();

    let scope_id =
        InlineScopeId::new(u32::try_from(inline_scopes.len()).expect("inline_scopes fit u32"));
    inline_scopes.push(InlineScope {
        callee: callee_identity,
        call_span,
        parent: parent_inline,
    });
    let nested_scope_offset = u32::try_from(inline_scopes.len()).expect("inline_scopes fit u32");
    for nested in remapped_nested_scopes.iter() {
        inline_scopes.push(InlineScope {
            callee: nested.callee.clone(),
            call_span: nested.call_span,
            parent: Some(match nested.parent {
                Some(p) => InlineScopeId::new(nested_scope_offset + p.0),
                None => scope_id,
            }),
        });
    }

    let mut local_map: Vec<Option<Local>> = Vec::with_capacity(callee_body.locals.len());
    let mut binds: Vec<Statement> = Vec::new();
    for (index, decl) in callee_body.locals.iter().enumerate() {
        let parameter = index
            .checked_sub(1)
            .and_then(|parameter| binding.parameters.get(parameter));
        if let Some(Argument {
            operand: Some(operand),
            optional: false,
        }) = parameter
            && callee_defs[index] == 0
            && let Some(source) = argument_local(body, site, operand)
            && body.locals[source.0].ty == local_types[index]
        {
            local_map.push(Some(source));
            continue;
        }
        let local = Local(body.locals.len());
        body.locals.push(LocalDecl {
            // The return place is `_0` only in a function of its own.
            name: if index == 0 { None } else { decl.name.clone() },
            ty: local_types[index].clone(),
            span: decl.span,
            // The debugger resolves scopes in the enclosing function's source.
            scope_span: None,
            is_captured: decl.is_captured,
            // The copy is told whether the argument was passed (below), so
            // its parameter holds only what was.
            maybe_omitted: false,
            // The program's `unknown`: the callee's own, a declared return
            // type (the return place loses its name here), or what a type
            // argument of `unknown` made of a declared type.
            checked_unknown: matches!(local_types[index], RuntimeTy::Unknown)
                && (decl.checked_unknown || index == 0 || !matches!(decl.ty, RuntimeTy::Unknown)),
        });
        local_map.push(Some(local));
        if let Some(Argument {
            operand: Some(operand),
            ..
        }) = parameter
        {
            // An argument goes into its parameter's type, which may be wider.
            binds.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(local),
                    value: contract::move_into(
                        interner,
                        facts,
                        body,
                        &Place::Local(local),
                        operand.clone(),
                    ),
                },
                span: call_span,
            });
        }
    }
    let return_is_read = super::count_local_uses(&callee_body)[0] > 0;
    // With no handler around the call, nothing can see the destination
    // between the callee's first write of its result and its return: a throw
    // leaves the frame. The callee then writes its result straight into the
    // destination, unless a parameter stands for that same local, which the
    // callee may still read after writing its result.
    if let Place::Local(destination) = &destination
        && unwind.is_none()
        && !return_is_read
        && !body.locals[destination.0].is_captured
        && body.locals[destination.0].ty == local_types[0]
        && !local_map[1..].contains(&Some(*destination))
    {
        local_map[0] = Some(*destination);
    }
    let return_local = local_map[0].unwrap_or_else(|| unreachable!("the return place is mapped"));
    let returns_in_place = destination == Place::Local(return_local);
    // A value computed into the return place may be computed into the
    // destination instead only when the destination is declared its type.
    let return_decl_ty = interner.resolve_runtime_ty(&body.locals[return_local.0].ty);
    let returns_at_its_type = crate::dispatch::place_ty(interner, body.declared(), &destination)
        .is_some_and(|ty| facts.equivalent(ty.as_ty(), return_decl_ty.as_ty()));

    let has_scoped_param = |ty: &DeclRuntimeTy| {
        baml_type::contains_ty_where(
            &baml_type::Ty::from(ty),
            &|t| matches!(t, baml_type::Ty::TypeVar(param) if param.is_scoped()),
        )
    };
    let callee_symbolic_args: Option<Vec<DeclRuntimeTy>> = (callee.reads_frame_types
        && callee.type_args.iter().flatten().any(has_scoped_param))
    .then(|| {
        callee
            .type_args
            .iter()
            .map(|arg| arg.clone().unwrap_or(DeclRuntimeTy::Unknown))
            .collect()
    });

    let base = body.blocks.len();
    let block_map: Vec<Option<BlockId>> = (0..callee_body.blocks.len())
        .map(|index| Some(BlockId(base + index)))
        .collect();
    for source in &callee_body.blocks {
        let mut block = source.clone();
        block.id = BlockId(base + source.id.0);
        // A throw or panic in the copy unwinds as one in the call did.
        block.unwind = unwind;
        block.handling = handling;
        block.shielded = shielded;
        block.inline = Some(match source.inline {
            Some(nested) => InlineScopeId::new(nested_scope_offset + nested.0),
            None => scope_id,
        });
        block
            .statements
            .retain(|statement| !statement.kind.is_hidden_trace_hook());
        for statement in &mut block.statements {
            // Whether each defaulted parameter was passed is known here: its
            // test is a constant, and its value a plain copy.
            if let StatementKind::Assign { value, .. } = &mut statement.kind {
                match value {
                    Rvalue::IsOmitted(Place::Local(parameter)) => {
                        let omitted = parameter
                            .0
                            .checked_sub(1)
                            .and_then(|index| binding.parameters.get(index))
                            .is_none_or(|argument| argument.operand.is_none());
                        *value = Rvalue::Use(Operand::Constant(Constant::Bool(omitted)));
                    }
                    Rvalue::Take(place) => {
                        *value = Rvalue::Use(Operand::Copy(place.clone()));
                    }
                    _ => {}
                }
            }
            super::rewrite_locals_in_statement(statement, &local_map);
            if !callee.cells.is_empty() {
                // A capture is declared the type of the caller's cell it
                // reads through to, so the statement keeps its meaning.
                super::for_each_place_in_statement(statement, &mut |place| {
                    read_through_captured_cell(place, &callee.cells);
                });
            }
            if callee.reads_frame_types {
                if let StatementKind::Assign {
                    value:
                        Rvalue::LoadType {
                            template,
                            scoped_ty,
                        },
                    ..
                } = &mut statement.kind
                {
                    let new_scoped_ty = callee_symbolic_args.as_ref().and_then(|sym_args| {
                        let sym = interner
                            .resolve_template(template)
                            .substitute_symbolic(sym_args);
                        has_scoped_param(&sym).then(|| Box::new(interner.intern_runtime_ty(&sym)))
                    });
                    substitute(template, &callee.frame);
                    if template.is_fully_concrete() {
                        *scoped_ty = None;
                    } else if new_scoped_ty.is_some() {
                        *scoped_ty = new_scoped_ty;
                    }
                } else {
                    memory::for_each_statement_template_mut(&mut statement.kind, &mut |template| {
                        substitute(template, &callee.frame);
                    });
                }
            }
        }
        match block.terminator.as_mut() {
            Some(Terminator::Return) => {
                // A value computed just before the return is computed into
                // the call's destination. Nothing runs between the two, so
                // the destination is written exactly when the call's result
                // would have been.
                if returns_in_place {
                    // Already written where the call's result goes.
                } else if !return_is_read
                    && returns_at_its_type
                    && let Some(Statement {
                        kind:
                            StatementKind::Assign {
                                destination: computed,
                                ..
                            },
                        ..
                    }) = block.statements.last_mut()
                    && *computed == Place::Local(return_local)
                {
                    *computed = destination.clone();
                } else {
                    // The result goes into the destination's type, which may
                    // be wider than the callee's return type.
                    block.statements.push(Statement {
                        kind: StatementKind::Assign {
                            destination: destination.clone(),
                            value: contract::move_into(
                                interner,
                                facts,
                                body,
                                &destination,
                                Operand::Copy(Place::Local(return_local)),
                            ),
                        },
                        span: source.terminator_span,
                    });
                }
                block.terminator = Some(Terminator::Goto { target });
            }
            Some(terminator) => {
                if callee.reads_frame_types {
                    memory::for_each_terminator_template_mut(terminator, &mut |template| {
                        substitute(template, &callee.frame);
                    });
                }
                super::rewrite_locals_in_terminator(terminator, &local_map);
                if !callee.cells.is_empty() {
                    super::for_each_place_in_terminator(terminator, &mut |place| {
                        read_through_captured_cell(place, &callee.cells);
                    });
                }
                super::rewrite_block_ids_in_terminator(terminator, &block_map);
                if let Terminator::Call { unwind: edge, .. }
                | Terminator::CallValue { unwind: edge, .. }
                | Terminator::VirtualCall { unwind: edge, .. }
                | Terminator::Await { unwind: edge, .. }
                | Terminator::HeapCall { unwind: edge, .. } = terminator
                {
                    *edge = unwind;
                }
            }
            None => unreachable!("a lowered block is terminated"),
        }
        body.blocks.push(block);
    }

    let call_block = &mut body.blocks[site.0];
    call_block.statements.extend(binds);
    call_block.terminator = Some(Terminator::Goto {
        target: BlockId(base + callee_body.entry.0),
    });
    true
}

/// The declared type of each of `callee`'s locals, as `body`, which calls
/// it, spells it (in `DeclName` space): each of the callee's `type_params`
/// replaced by the type `type_args` holds for its slot. `None` when a local's
/// type names a parameter the call says nothing about: its own name means
/// nothing in the caller, and the call stays a call. With no `type_params`
/// the callee is a closure, whose types already read as its caller's do.
/// `first_argument` is what the call passes for the callee's first parameter.
/// Each type is in its normal form ([`crate::ir::normal_ty`]): a substitution
/// can nest a union or repeat a member.
#[expect(clippy::too_many_arguments)]
fn local_types_in_caller<'db>(
    caller_lookup: &(impl BcuLookup<'db> + ?Sized),
    callee_lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    body: &MirFunctionBody,
    callee: &MirFunctionBody,
    type_params: Option<&[baml_type::ParamTy]>,
    type_args: &[Option<DeclRuntimeTy>],
    first_argument: Option<&Operand>,
) -> Option<Vec<DeclRuntimeTy>> {
    let db = caller_lookup.db();
    let declared: Vec<DeclRuntimeTy> = callee
        .locals
        .iter()
        .map(|decl| callee_lookup.resolve_runtime_ty(&decl.ty))
        .collect();
    let Some(params) = type_params else {
        return Some(declared);
    };
    let mut args = type_args.to_vec();
    args.resize(params.len(), None);
    // A method's receiver also says what its owner's parameters are: called
    // on a `Plan<int, never>`, the `self: Plan<T, E>` of the callee gives
    // `T` and `E`, on an `int[]` the `self: T[]` of an array method gives
    // `T`, and on a `Point` the `self: Self` of a default method gives `Self`.
    if let Some(receiver) = callee.locals.get(1)
        && receiver
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() == "self")
        && let Some(Operand::Copy(Place::Local(passed)) | Operand::Move(Place::Local(passed))) =
            first_argument
    {
        let actual_ty = caller_lookup.resolve_runtime_ty(&body.locals[passed.0].ty);
        bind_type_params(&declared[1], &actual_ty, params, &mut args);
    }
    let runtime = crate::RuntimeLowering::of(db, caller_lookup.root());
    let mut unbound = false;
    let types = declared
        .iter()
        .map(|ty| {
            // A type argument is spelled as the call wrote it.
            crate::ir::normal_ty(
                facts,
                &type_in_caller(db, runtime, facts, ty, params, &args, &mut unbound),
            )
        })
        .collect();
    (!unbound).then_some(types)
}

/// Fill each empty slot of `args` whose parameter `declared` names with what
/// `actual`, a type of the same value, holds in its place. Two types line up
/// when they have the same owner: a class by its head, a builtin by the
/// declaration the compiler alias table says carries its members, so `T[]`
/// against `int[]` gives `T` and `map<K, V>` against `map<string, int>`
/// gives `K` and `V`.
fn bind_type_params(
    declared: &DeclRuntimeTy,
    actual: &DeclRuntimeTy,
    params: &[baml_type::ParamTy],
    args: &mut [Option<DeclRuntimeTy>],
) {
    #[derive(PartialEq)]
    enum Owner {
        Class(baml_type::DeclName),
        Builtin(baml_type::compiler_aliases::Definition),
    }
    fn owner(ty: &DeclRuntimeTy) -> Option<(Owner, Vec<DeclRuntimeTy>)> {
        if let DeclRuntimeTy::Class(class, args) = ty {
            return Some((Owner::Class(class.clone()), args.to_vec()));
        }
        let interned = baml_type::interned::Ty::from_plain(&baml_type::Ty::from(ty));
        let (definition, args) = baml_type::compiler_aliases::member_owner(&interned)?;
        let args = args
            .iter()
            .map(|arg| {
                let closed = baml_type::interned::ClosedTy::try_from(arg).ok()?;
                DeclRuntimeTy::try_from(&closed.to_plain()).ok()
            })
            .collect::<Option<_>>()?;
        Some((Owner::Builtin(definition), args))
    }
    if let DeclRuntimeTy::TypeVar(param) = declared {
        if let Some(slot) = params.iter().position(|candidate| candidate == param)
            && args[slot].is_none()
        {
            args[slot] = Some(actual.clone());
        }
        return;
    }
    if let (Some((declared_owner, declared_args)), Some((actual_owner, actual_args))) =
        (owner(declared), owner(actual))
        && declared_owner == actual_owner
        && declared_args.len() == actual_args.len()
    {
        for (declared, actual) in declared_args.iter().zip(&actual_args) {
            bind_type_params(declared, actual, params, args);
        }
    }
}

/// `ty` with each of `params` replaced by the type `args` holds for its
/// slot; a type parameter with none sets `unbound`. A union is spelled as
/// the checker spells one after the substitution, so `T | E` at `T = never`
/// is `E`, and at `T = E` is `E` too. A projection whose base the
/// substitution made concrete is the type it names, as the checker resolves
/// it: `(T as Iterable).Item` at `T = string` is `string`.
fn type_in_caller(
    db: &dyn crate::Db,
    runtime: crate::RuntimeLowering<'_>,
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    ty: &DeclRuntimeTy,
    params: &[baml_type::ParamTy],
    args: &[Option<DeclRuntimeTy>],
    unbound: &mut bool,
) -> DeclRuntimeTy {
    match ty {
        DeclRuntimeTy::TypeVar(param) => params
            .iter()
            .position(|candidate| candidate == param)
            .and_then(|slot| args[slot].clone())
            .unwrap_or_else(|| {
                *unbound = true;
                ty.clone()
            }),
        DeclRuntimeTy::Union(members) => crate::ir::union_of(
            facts,
            members
                .iter()
                .map(|member| type_in_caller(db, runtime, facts, member, params, args, unbound)),
        ),
        DeclRuntimeTy::AssociatedTypeProjection { .. } => {
            let substituted = ty.map_children(&mut |child| {
                type_in_caller(db, runtime, facts, child, params, args, unbound)
            });
            let reduced = baml_compiler2_hir_ty::package_interface::reduce_ground_projections(
                db,
                &baml_type::Ty::from(&substituted),
                8,
            );
            baml_type::lower_to_runtime(&reduced, runtime.aliases).unwrap_or(substituted)
        }
        _ => ty.map_children(&mut |child| {
            type_in_caller(db, runtime, facts, child, params, args, unbound)
        }),
    }
}

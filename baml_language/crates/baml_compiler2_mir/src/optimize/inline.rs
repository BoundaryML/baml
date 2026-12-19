use std::borrow::Cow;

use baml_base::SourceRoot;
use baml_compiler2_hir::{
    item_data::{function_data, function_trace_hook},
    loc::{DeclRef, FunctionLoc},
};
use baml_type::normalize::TypeContext;
use rustc_hash::FxHashMap;

use super::{contract, devirtualize};
use crate::{
    BasicBlock, BcuLookup, BcuModule, BcuResolver, BlockId, CellId, Constant, DeclRuntimeTy,
    InlineCallee, InlineScope, InlineScopeId, Local, LocalDecl, MirFunction, MirFunctionBody,
    MirFunctionKind, ModuleInterner, Operand, OptLevel, Place, RuntimeTy, Rvalue, Statement,
    StatementKind, SyntheticKind, Terminator, TyTemplate, TypeTest, memory,
};

pub(crate) type ForeignResolvers<'db> =
    FxHashMap<SourceRoot, (&'db BcuModule, BcuResolver<'db, 'db>)>;

pub(crate) const MAX_CALLEE_SIZE: usize = 24;

pub(crate) const MAX_HIGHER_ORDER_CALLEE_SIZE: usize = 96;

pub(crate) const MAX_DEPTH: usize = 4;

pub(crate) const MAX_GROWTH: usize = 400;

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
    let mut changed = false;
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
        crate::dispatch::resolve_block(interner, frame, body, site);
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
            && let Some(binding) = bind_arguments(&callee, &body.blocks[index])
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

pub(crate) fn release_cells(function: &mut MirFunction) -> bool {
    let mut released = false;
    if let MirFunctionKind::Bytecode(body) = &mut function.kind {
        released |= release_body_cells(body);
    }
    for lambda in &mut function.lambdas {
        released |= release_cells(lambda);
    }
    released
}

fn value_place(place: &mut Place, plain: &[bool]) {
    match place {
        Place::Deref(CellId::Local(local)) if plain[local.0] => {
            *place = Place::Local(*local);
        }
        Place::Field { base, .. } | Place::Index { base, .. } => value_place(base, plain),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => {}
    }
}

fn release_body_cells(body: &mut MirFunctionBody) -> bool {
    let mut plain: Vec<bool> = body.locals.iter().map(|local| local.is_captured).collect();
    for block in &body.blocks {
        for statement in &block.statements {
            if let StatementKind::Assign {
                value: Rvalue::MakeClosure { captures, .. },
                ..
            } = &statement.kind
            {
                for capture in captures {
                    if let Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) =
                        capture
                    {
                        plain[local.0] = false;
                    }
                }
            }
        }
    }
    if !plain.contains(&true) {
        return false;
    }
    for block in &mut body.blocks {
        block.statements.retain(|statement| {
            !matches!(
                &statement.kind,
                StatementKind::FreshCell { local, .. } if plain[local.0]
            )
        });
        for statement in &mut block.statements {
            super::for_each_place_in_statement(statement, &mut |place| value_place(place, &plain));
        }
        if let Some(terminator) = &mut block.terminator {
            super::for_each_place_in_terminator(terminator, &mut |place| {
                value_place(place, &plain);
            });
        }
    }
    for (local, plain) in body.locals.iter_mut().zip(&plain) {
        if *plain {
            local.is_captured = false;
        }
    }
    true
}

enum CalleeBody<'a, 'db> {
    Local(&'a MirFunctionBody),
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

struct Callee<'a, 'db> {
    identity: PendingIdentity<'db>,
    body: CalleeBody<'a, 'db>,
    arity: usize,
    declared: baml_type::CallLayout,
    frame: Vec<Option<TyTemplate>>,
    type_params: Option<Vec<baml_type::ParamTy>>,
    type_args: Vec<Option<DeclRuntimeTy>>,
    reads_frame_types: bool,
    cells: Vec<CellId>,
    receiver: Option<Operand>,
    cost: usize,
}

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
            let Some(DeclRef::Source(function)) = interner.resolve_function_ref(*func_id) else {
                return None;
            };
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
            let Some(DeclRef::Source(function)) = interner.resolve_function_ref(*func) else {
                return None;
            };
            let type_arguments = type_args
                .iter()
                .cloned()
                .map(|argument| Some(TypeArgument::concrete(interner, argument)))
                .collect();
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
            match callable_of(interner, body, arity, site, *value)? {
                Callable::Closure(closure) => {
                    closure_callee(interner, current_callee, &lambdas[closure.lambda], closure)?
                }
                Callable::Function(function, type_arguments) => declared_callee(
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
                )?,
                Callable::BoundMethod(function, receiver) => Callee {
                    receiver: Some(receiver),
                    ..declared_callee(
                        interner,
                        local_module,
                        foreign_resolvers,
                        &scope,
                        function,
                        Vec::new(),
                        || false,
                    )?
                },
            }
        }
        _ => return None,
    };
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
    (!callee.reads_frame_types || substitutes(callee.body.mir_body(), &callee.frame))
        .then_some(callee)
}

struct Scope {
    package: baml_base::SourceRoot,
    opt: OptLevel,
}

struct TypeArgument {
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
}

fn calls_a_value(body: &MirFunctionBody) -> bool {
    body.blocks.iter().any(|block| {
        matches!(
            &block.terminator,
            Some(
                Terminator::CallValue { .. }
                    | Terminator::Call {
                        callee: Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_)),
                        ..
                    }
            )
        )
    })
}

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
        let Some(Callable::Closure(closure)) = callable_of(lookup, body, arity, site, *value)
        else {
            return false;
        };
        closure_callee(lookup, current_callee, &lambdas[closure.lambda], closure).is_some()
    })
}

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
    if !crate::escape::can_summarize(db, package, function) {
        return None;
    }
    if keeps_frame_for_trace(db, function)
        || !baml_compiler2_hir::item_data::function_has_body(db, function)
    {
        return None;
    }

    let (body, arity, declared, cost, reads_frame_types) = if callee_package == package {
        let func_id = interner.local_func_id(function)?;
        let mir = &local_module.funcs.get_local(func_id)?.body;
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            return None;
        };
        if !mir.lambdas.is_empty() || body.locals.iter().any(|local| local.is_captured) {
            return None;
        }
        let (size, reads_frame_types) = body_cost(interner, Some(function), body)?;
        let fits = size <= MAX_CALLEE_SIZE
            || (size <= MAX_HIGHER_ORDER_CALLEE_SIZE && calls_a_value(body) && passes_a_closure());
        if !fits {
            return None;
        }
        (
            CalleeBody::Local(body),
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
        let (size, reads_frame_types) = body_cost(resolver, Some(function), foreign_body)?;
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
            foreign_mir.arity,
            foreign_mir.layout.clone(),
            size,
            reads_frame_types,
        )
    };

    Some(Callee {
        identity: PendingIdentity::Declared(function),
        body,
        arity,
        declared,
        type_params: Some(crate::dispatch::frame_params(db, Some(function))),
        type_args: type_arguments
            .iter()
            .map(|argument| argument.as_ref().map(|argument| argument.ty.clone()))
            .collect(),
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
    let (cost, reads_frame_types) = body_cost(lookup, None, body)?;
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

enum Callable<'db> {
    Closure(KnownClosure),
    Function(FunctionLoc<'db>, Vec<Option<TypeArgument>>),
    BoundMethod(FunctionLoc<'db>, Operand),
}

struct KnownClosure {
    lambda: usize,
    cells: Vec<CellId>,
}

fn callable_of<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    site: BlockId,
    value: Local,
) -> Option<Callable<'db>> {
    if value.0 <= arity {
        return None;
    }
    let defs = super::count_local_defs(body);
    let mut value = value;
    let mut steps = vec![(site, body.blocks[site.0].statements.len())];
    for _ in 0..body.locals.len() {
        if value.0 <= arity || defs[value.0] != 1 {
            return None;
        }
        let (at, definition) = body.blocks.iter().find_map(|block| {
            block
                .statements
                .iter()
                .enumerate()
                .find_map(|(index, statement)| match &statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: definition,
                    } if *local == value => Some(((block.id, index), definition)),
                    _ => None,
                })
        })?;
        steps.push(at);
        if let Some(source) = definition.moved_local() {
            value = source;
            continue;
        }
        match definition {
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                ..
            } => {
                let cells = captures
                    .iter()
                    .map(|capture| match capture {
                        Operand::Copy(place) | Operand::Move(place) => {
                            CellId::try_from(place.clone()).ok()
                        }
                        Operand::Constant(_) => None,
                    })
                    .collect::<Option<Vec<_>>>()?;
                let captured: Vec<Local> = cells.iter().filter_map(CellId::local).collect();
                if !captured.is_empty()
                    && steps
                        .windows(2)
                        .any(|step| fresh_cell_between(body, step[1], step[0], &captured))
                {
                    return None;
                }
                return Some(Callable::Closure(KnownClosure {
                    lambda: *lambda_idx,
                    cells,
                }));
            }
            Rvalue::Use(Operand::Constant(Constant::Function(func_id))) => {
                let DeclRef::Source(function) = lookup.resolve_function_ref(*func_id)? else {
                    return None;
                };
                return Some(Callable::Function(function, Vec::new()));
            }
            Rvalue::Use(Operand::Constant(Constant::GenericFunction { func, type_args })) => {
                let DeclRef::Source(function) = lookup.resolve_function_ref(*func)? else {
                    return None;
                };
                let frame = type_args
                    .iter()
                    .cloned()
                    .map(|argument| Some(TypeArgument::concrete(lookup, argument)))
                    .collect();
                return Some(Callable::Function(function, frame));
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver:
                    receiver @ (Operand::Copy(Place::Local(bound)) | Operand::Move(Place::Local(bound))),
                frame: crate::BoundFrame::Receiver,
            } => {
                let DeclRef::Source(function) = lookup.resolve_function_ref(*func)? else {
                    return None;
                };
                let written = defs[bound.0];
                let unchanged = if bound.0 <= arity {
                    written == 0
                } else {
                    written == 1
                };
                return (unchanged && !body.locals[bound.0].is_captured)
                    .then(|| Callable::BoundMethod(function, receiver.clone()));
            }
            _ => return None,
        }
    }
    None
}

fn statement_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    matches_stmt: impl Fn(&Statement) -> bool,
) -> bool {
    let any_match = |statements: &[Statement]| statements.iter().any(&matches_stmt);
    let (start, end) = (&body.blocks[from.0.0], &body.blocks[to.0.0]);
    if from.0 == to.0 && from.1 < to.1 {
        return any_match(&start.statements[from.1 + 1..to.1]);
    }
    if any_match(&start.statements[from.1 + 1..]) || any_match(&end.statements[..to.1]) {
        return true;
    }
    let successors = |block: &BasicBlock| {
        block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind)
            .collect::<Vec<_>>()
    };
    let mut predecessors: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        for successor in successors(block) {
            predecessors[successor.0].push(block.id);
        }
    }
    let reach = |seeds: Vec<BlockId>, next: &dyn Fn(BlockId) -> Vec<BlockId>| {
        let mut seen = vec![false; body.blocks.len()];
        let mut pending = seeds;
        while let Some(block) = pending.pop() {
            if block != from.0 && !std::mem::replace(&mut seen[block.0], true) {
                pending.extend(next(block));
            }
        }
        seen
    };
    let after = reach(successors(start), &|block| {
        successors(&body.blocks[block.0])
    });
    let backward = |seeds: Vec<BlockId>| reach(seeds, &|block| predecessors[block.0].clone());
    let before = backward(predecessors[to.0.0].clone());
    if body
        .blocks
        .iter()
        .any(|block| after[block.id.0] && before[block.id.0] && any_match(&block.statements))
    {
        return true;
    }
    let handler_reaches_to = from.1 > 0
        && start
            .unwind
            .is_some_and(|handler| handler == to.0 || before[handler.0]);
    if !handler_reaches_to {
        return false;
    }
    let entered_again = successors(start).contains(&from.0)
        || predecessors[from.0.0]
            .iter()
            .any(|predecessor| after[predecessor.0]);
    if !entered_again {
        return false;
    }
    let before_entering_again = backward(predecessors[from.0.0].clone());
    any_match(&start.statements[..from.1])
        || body.blocks.iter().any(|block| {
            after[block.id.0] && before_entering_again[block.id.0] && any_match(&block.statements)
        })
}

fn fresh_cell_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    locals: &[Local],
) -> bool {
    statement_between(body, from, to, |statement| {
        matches!(
            &statement.kind,
            StatementKind::FreshCell { local, .. } if locals.contains(local)
        )
    })
}

fn bind_type_between(
    body: &MirFunctionBody,
    from: (BlockId, usize),
    to: (BlockId, usize),
    slots: &[u32],
) -> bool {
    if slots.is_empty() {
        return false;
    }
    let matches_bind = |statement: &Statement| {
        matches!(
            &statement.kind,
            StatementKind::Intrinsic {
                op: crate::IntrinsicOp::BindType { slot, .. },
                ..
            } if slots.contains(slot)
        )
    };
    if !body
        .blocks
        .iter()
        .any(|block| block.statements.iter().any(&matches_bind))
    {
        return false;
    }
    statement_between(body, from, to, matches_bind)
}

fn type_argument<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    site: BlockId,
    argument: &Operand,
    generics: &[DeclRuntimeTy],
) -> Option<TypeArgument> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = argument else {
        return None;
    };
    if local.0 <= arity || super::count_local_defs(body)[local.0] != 1 {
        return None;
    }
    body.blocks.iter().find_map(|block| {
        block
            .statements
            .iter()
            .enumerate()
            .find_map(|(stmt_idx, statement)| match &statement.kind {
                StatementKind::Assign {
                    destination: Place::Local(defined),
                    value:
                        Rvalue::LoadType {
                            template,
                            scoped_ty,
                        },
                } if defined == local => {
                    let ty = match scoped_ty {
                        Some(ty) if !template.is_fully_concrete() => lookup.resolve_runtime_ty(ty),
                        _ => lookup
                            .resolve_template(template)
                            .substitute_symbolic(generics),
                    };
                    let mut slots = Vec::new();
                    template.for_each_type_arg_ref(&mut |slot| {
                        if !slots.contains(&slot) {
                            slots.push(slot);
                        }
                    });
                    let to = (site, body.blocks[site.0].statements.len());
                    let template = (!bind_type_between(body, (block.id, stmt_idx), to, &slots))
                        .then(|| template.clone());
                    Some(TypeArgument { template, ty })
                }
                _ => None,
            })
    })
}

fn substitute(template: &mut TyTemplate, frame: &[Option<TyTemplate>]) {
    template.replace_type_arg_refs(&mut |slot| {
        frame
            .get(slot as usize)
            .cloned()
            .flatten()
            .unwrap_or(TyTemplate::TypeArgRef(slot))
    });
}

fn substitutes(body: &MirFunctionBody, frame: &[Option<TyTemplate>]) -> bool {
    let mut whole = true;
    let mut check = |template: &mut TyTemplate| {
        let mut reads = false;
        let mut all_bound = true;
        template.for_each_type_arg_ref(&mut |slot| {
            reads = true;
            match frame.get(slot as usize).and_then(Option::as_ref) {
                Some(arg) if !arg.has_projection() => {}
                _ => all_bound = false,
            }
        });
        if reads {
            whole &= all_bound && !template.has_projection();
        }
    };
    for block in &body.blocks {
        for statement in &block.statements {
            if let StatementKind::Assign {
                value: Rvalue::IsType { test, .. },
                ..
            } = &statement.kind
                && tests_a_frame_type(test)
            {
                return false;
            }
            if let StatementKind::Assign {
                value:
                    Rvalue::MakeVirtualFunction {
                        self_ty, type_args, ..
                    },
                ..
            } = &statement.kind
                && !type_args.is_empty()
            {
                let mut reads_frame = false;
                self_ty.for_each_type_arg_ref(&mut |_| reads_frame = true);
                if reads_frame {
                    return false;
                }
            }
            if let StatementKind::Assign {
                value:
                    Rvalue::LoadType {
                        template,
                        scoped_ty: Some(_),
                    },
                ..
            } = &statement.kind
            {
                let mut replaced = template.clone();
                substitute(&mut replaced, frame);
                if !replaced.is_fully_concrete() {
                    return false;
                }
            }
            memory::for_each_statement_template_mut(&mut statement.kind.clone(), &mut check);
        }
        if let Some(terminator) = &block.terminator {
            if let Terminator::NarrowBind { test, .. } = terminator
                && tests_a_frame_type(test)
            {
                return false;
            }
            memory::for_each_terminator_template_mut(&mut terminator.clone(), &mut check);
        }
    }
    whole
}

fn tests_a_frame_type(test: &TypeTest) -> bool {
    let mut reads = false;
    if let TypeTest::Template(template) = test {
        template.for_each_type_arg_ref(&mut |_| reads = true);
    }
    reads
}

pub(crate) fn traced<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function_trace_hook(db, function).is_some() || keeps_frame_for_trace(db, function)
}

fn keeps_frame_for_trace<'db>(db: &'db dyn crate::Db, function: FunctionLoc<'db>) -> bool {
    function_data(db, function).metadata.trace_passthrough
        || baml_compiler2_hir::item_data::function_llm_meta(db, function).is_some()
        || crate::lower::is_model_invoke(db, function)
}

fn body_cost<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    function: Option<FunctionLoc<'db>>,
    body: &MirFunctionBody,
) -> Option<(usize, bool)> {
    let mut reads_frame_types = false;
    let mut cost = 0;
    for block in &body.blocks {
        if block.unwind.is_some()
            || block.handling.is_some()
            || block.landing.is_some()
            || block.shielded
        {
            return None;
        }
        for statement in &block.statements {
            match &statement.kind {
                kind if kind.is_hidden_trace_hook() => {}
                StatementKind::Intrinsic { .. } | StatementKind::FreshCell { .. } => return None,
                StatementKind::Assign { value, .. } => {
                    if matches!(
                        value,
                        Rvalue::TraceHookSettings { .. }
                            | Rvalue::CurrentPackage
                            | Rvalue::MakeClosure { .. }
                    ) {
                        return None;
                    }
                }
                StatementKind::Drop(_)
                | StatementKind::VirtualFieldStore { .. }
                | StatementKind::StoreGlobal { .. }
                | StatementKind::Nop => {}
            }
            memory::walk_statement_type_slots(&statement.kind, &mut |_| reads_frame_types = true);
        }
        let terminator = block.terminator.as_ref()?;
        match terminator {
            Terminator::Spawn { .. } | Terminator::Await { .. } | Terminator::Rethrow { .. } => {
                return None;
            }
            Terminator::HeapCall { op, .. } if op.may_suspend() => {
                return None;
            }
            terminator if super::calls_io_function(lookup, terminator) => return None,
            Terminator::Call {
                has_trace: true, ..
            }
            | Terminator::CallValue {
                has_trace: true, ..
            }
            | Terminator::VirtualCall {
                has_trace: true, ..
            } => return None,
            Terminator::Call {
                callee:
                    Operand::Constant(
                        Constant::Function(func_id)
                        | Constant::GenericFunction { func: func_id, .. },
                    ),
                ..
            } if lookup.resolve_function_ref(*func_id).is_some_and(
                |callee| matches!(callee, DeclRef::Source(loc) if Some(loc) == function),
            ) =>
            {
                return None;
            }
            _ => {}
        }
        memory::walk_terminator_type_slots(terminator, &mut |_| reads_frame_types = true);
        let takes_only = !block.statements.is_empty()
            && block.statements.iter().all(|statement| {
                matches!(
                    statement.kind,
                    StatementKind::Assign {
                        value: Rvalue::Take(_),
                        ..
                    }
                )
            });
        if !takes_only {
            let free = block
                .statements
                .iter()
                .filter(|statement| {
                    matches!(
                        statement.kind,
                        StatementKind::Assign {
                            value: Rvalue::Narrow(_) | Rvalue::Widen(_),
                            ..
                        }
                    ) || statement.kind.is_hidden_trace_hook()
                })
                .count();
            cost += block.statements.len() - free + 1;
        }
    }
    Some((cost, reads_frame_types))
}

struct Binding {
    parameters: Vec<Argument>,
}

struct Argument {
    operand: Option<Operand>,
    optional: bool,
}

fn bind_arguments(callee: &Callee<'_, '_>, block: &BasicBlock) -> Option<Binding> {
    let (args, mut argument_layout) = match &block.terminator {
        Some(Terminator::Call {
            args, ntypeargs, ..
        }) => (args[*ntypeargs..].to_vec(), None),
        Some(Terminator::CallValue { args, layout, .. }) => (args.clone(), Some(layout.clone())),
        _ => return None,
    };
    let mut args: Vec<Operand> = args;
    if let Some(receiver) = &callee.receiver {
        args.insert(0, receiver.clone());
        if let Some(layout) = &mut argument_layout {
            layout.0.insert(0, None);
        }
    }
    let (declared, arity) = (&callee.declared, callee.arity);
    if declared.len() != arity {
        return None;
    }
    let slots: Vec<Option<usize>> = match &argument_layout {
        None => (0..arity).map(Some).collect(),
        Some(layout) => layout.map_to(declared).ok()?,
    };
    if argument_layout
        .as_ref()
        .map_or(arity, baml_type::CallLayout::len)
        != args.len()
    {
        return None;
    }
    let parameters = slots
        .into_iter()
        .zip(&declared.0)
        .map(|(slot, declared)| Argument {
            operand: slot
                .map(|slot| args[slot].clone())
                .filter(|operand| !matches!(operand, Operand::Constant(Constant::OmittedArg))),
            optional: declared.is_some(),
        })
        .collect();
    Some(Binding { parameters })
}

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

    let callee_body: Cow<'_, MirFunctionBody> = match &callee.body {
        CalleeBody::Local(cb) => Cow::Borrowed(cb),
        CalleeBody::Foreign { body: cb, resolver } => {
            Cow::Owned(crate::bcu::remap_mir_body(cb, resolver, interner))
        }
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
            name: if index == 0 { None } else { decl.name.clone() },
            ty: local_types[index].clone(),
            span: decl.span,
            scope_span: None,
            is_captured: decl.is_captured,
            maybe_omitted: false,
            checked_unknown: matches!(local_types[index], RuntimeTy::Unknown)
                && (decl.checked_unknown || index == 0 || !matches!(decl.ty, RuntimeTy::Unknown)),
        });
        local_map.push(Some(local));
        if let Some(Argument {
            operand: Some(operand),
            ..
        }) = parameter
        {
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
        debug_assert!(
            source.inline.is_none(),
            "inlined callee comes from pre-inlining MIR and must have no inline scopes"
        );
        let mut block = source.clone();
        block.id = BlockId(base + source.id.0);
        block.unwind = unwind;
        block.handling = handling;
        block.shielded = shielded;
        block.inline = Some(scope_id);
        block
            .statements
            .retain(|statement| !statement.kind.is_hidden_trace_hook());
        for statement in &mut block.statements {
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
                if returns_in_place {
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
            crate::ir::normal_ty(
                facts,
                &type_in_caller(db, runtime, facts, ty, params, &args, &mut unbound),
            )
        })
        .collect();
    (!unbound).then_some(types)
}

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

fn read_through_captured_cell(place: &mut Place, cells: &[CellId]) {
    match place {
        Place::Deref(cell) => {
            if let CellId::Capture(index) = cell {
                *cell = cells[*index];
            }
        }
        Place::Field { base, .. } | Place::Index { base, .. } => {
            read_through_captured_cell(base, cells);
        }
        Place::Local(_) | Place::Capture(_) => {}
    }
}

fn argument_local(body: &MirFunctionBody, site: BlockId, operand: &Operand) -> Option<Local> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = operand else {
        return None;
    };
    let mut local = *local;
    let statements = &body.blocks[site.0].statements;
    if body.locals[local.0].name.is_none()
        && let Some(definition) = statements
            .iter()
            .rposition(|statement| defines(&statement.kind, local))
        && let StatementKind::Assign {
            destination: Place::Local(_),
            value:
                Rvalue::Use(Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source))),
        } = &statements[definition].kind
        && !statements[definition + 1..]
            .iter()
            .any(|statement| defines(&statement.kind, *source))
    {
        local = *source;
    }
    (!body.locals[local.0].is_captured).then_some(local)
}

pub(super) fn defines(kind: &StatementKind, local: Local) -> bool {
    match kind {
        StatementKind::Assign { destination, .. } => destination.base_local() == Some(local),
        StatementKind::FreshCell { local: cell, .. } => *cell == local,
        StatementKind::Drop(_)
        | StatementKind::Intrinsic { .. }
        | StatementKind::VirtualFieldStore { .. }
        | StatementKind::StoreGlobal { .. }
        | StatementKind::Nop => false,
    }
}

pub(super) fn terminator_defines(terminator: &Terminator, local: Local) -> bool {
    match terminator {
        Terminator::NarrowBind { destination, .. } => *destination == local,
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::HeapCall { destination, .. }
        | Terminator::Spawn {
            future: destination,
            ..
        } => destination.base_local() == Some(local),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuntimeTy;

    fn block(id: usize, statements: Vec<StatementKind>, terminator: Terminator) -> BasicBlock {
        let mut block = BasicBlock::new(BlockId(id));
        block.statements = statements
            .into_iter()
            .map(|kind| Statement { kind, span: None })
            .collect();
        block.terminator = Some(terminator);
        block
    }

    fn goto(target: usize) -> Terminator {
        Terminator::Goto {
            target: BlockId(target),
        }
    }

    fn fresh(local: usize) -> StatementKind {
        StatementKind::FreshCell {
            local: Local(local),
            carry_value: false,
        }
    }

    fn make() -> StatementKind {
        StatementKind::Assign {
            destination: Place::Local(Local(2)),
            value: Rvalue::MakeClosure {
                lambda_idx: 0,
                captures: vec![Operand::Copy(Place::Local(Local(1)))],
                type_arg_templates: Vec::new(),
            },
        }
    }

    fn call(next: usize) -> Terminator {
        Terminator::CallValue {
            has_trace: false,
            layout: baml_type::CallLayout::default(),
            callee: Operand::copy_local(Local(2)),
            args: Vec::new(),
            destination: Place::Local(Local(0)),
            target: BlockId(next),
            unwind: None,
        }
    }

    fn body(blocks: Vec<BasicBlock>) -> MirFunctionBody {
        MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals: (0..3)
                .map(|index| LocalDecl {
                    name: None,
                    ty: RuntimeTy::int(),
                    span: None,
                    scope_span: None,
                    is_captured: index == 1,
                    maybe_omitted: false,
                    checked_unknown: false,
                })
                .collect(),
        }
    }

    fn known(body: &MirFunctionBody, site: usize) -> bool {
        let db = super::contract::tests::TestDb::default();
        let root = super::contract::tests::test_root(&db);
        let lookup = super::contract::tests::TestLookup::new(&db, root);
        matches!(
            callable_of(&lookup, body, 0, BlockId(site), Local(2)),
            Some(Callable::Closure(_))
        )
    }

    #[test]
    fn a_closure_called_with_its_captured_cell_still_in_place_is_known() {
        let body = body(vec![
            block(0, vec![fresh(1), make()], goto(1)),
            block(1, vec![], call(2)),
            block(2, vec![], Terminator::Return),
        ]);
        assert!(known(&body, 1));
    }

    #[test]
    fn a_new_cell_between_making_and_calling_hides_the_closure() {
        for at in 0..3 {
            let mut blocks = vec![
                block(0, vec![fresh(1), make()], goto(1)),
                block(1, vec![], goto(2)),
                block(2, vec![], call(3)),
                block(3, vec![], Terminator::Return),
            ];
            blocks[at].statements.push(Statement {
                kind: fresh(1),
                span: None,
            });
            assert!(!known(&body(blocks), 2), "new cell in bb{at}");
        }
    }

    #[test]
    fn a_new_cell_each_iteration_before_the_closure_is_made_does_not() {
        let body = body(vec![
            block(0, vec![], goto(1)),
            block(1, vec![fresh(1), make()], call(2)),
            block(
                2,
                vec![],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(3),
                },
            ),
            block(3, vec![], Terminator::Return),
        ]);
        assert!(known(&body, 1));
    }

    #[test]
    fn a_new_cell_on_the_way_around_a_loop_hides_a_closure_made_before_it() {
        let body = body(vec![
            block(0, vec![fresh(1), make()], goto(1)),
            block(1, vec![], call(2)),
            block(
                2,
                vec![fresh(1)],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(3),
                },
            ),
            block(3, vec![], Terminator::Return),
        ]);
        assert!(!known(&body, 1));
    }

    fn loop_with_a_handler_that_calls(mut make_block: BasicBlock) -> MirFunctionBody {
        make_block.unwind = Some(BlockId(3));
        body(vec![
            block(0, vec![], goto(1)),
            make_block,
            block(
                2,
                vec![],
                Terminator::Branch {
                    condition: Operand::copy_local(Local(0)),
                    then_block: BlockId(1),
                    else_block: BlockId(4),
                },
            ),
            block(3, vec![], call(4)),
            block(4, vec![], Terminator::Return),
        ])
    }

    #[test]
    fn a_new_cell_then_a_throw_ahead_of_the_closure_hides_the_one_made_last_time() {
        let body = loop_with_a_handler_that_calls(block(1, vec![fresh(1), make()], goto(2)));
        assert!(!known(&body, 3));
    }

    #[test]
    fn a_new_cell_on_the_way_back_to_a_throw_ahead_of_the_closure_hides_it() {
        let mut body = loop_with_a_handler_that_calls(block(
            1,
            vec![
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(Local(0))),
                },
                make(),
            ],
            goto(2),
        ));
        body.blocks[2].statements.push(Statement {
            kind: fresh(1),
            span: None,
        });
        assert!(!known(&body, 3));
    }

    #[test]
    fn a_handler_reached_only_after_the_closure_is_made_still_knows_it() {
        let mut body = loop_with_a_handler_that_calls(block(1, vec![make()], goto(2)));
        body.blocks[0].statements.push(Statement {
            kind: fresh(1),
            span: None,
        });
        assert!(known(&body, 3));
    }
}

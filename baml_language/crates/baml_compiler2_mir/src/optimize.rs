//! Post-lowering MIR optimization passes.
//!
//! Runs after `MirBuilder::build()` and performs:
//! 1. CFG cleanup, copy propagation, and dead store/local elimination to convergence
//! 2. Scalar constant folding and branch simplification at O2, within that loop
//! 3. Infallible operand-prefix materialization at O1 and above
//! 4. RPO block reordering

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt,
};

use crate::{
    BasicBlock, BcuLookup, BlockId, CellId, DeclRuntimeTy, InlineCallee, Local, MirFunction,
    MirFunctionBody, MirFunctionKind, ModuleInterner, Operand, Place, ResolvedFunc, Terminator,
    memory,
};

pub(crate) mod contract;
mod devirtualize;
mod effects;
pub(crate) mod inline;
mod loops;
mod narrowing;
mod redundancy;
mod scalar_replace;
mod values;

/// Run all optimization passes on a MIR function.
pub(crate) fn optimize_function(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
    opt: crate::OptLevel,
) {
    let arity = func.arity;
    let MirFunctionKind::Bytecode(body) = &mut func.kind else {
        return; // nothing to clean up on builtins
    };
    optimize_body(
        body,
        arity,
        opt,
        (opt >= crate::OptLevel::Two).then_some(&mut *interner),
    );
    // Last, after every pass that can sharpen a dispatch operand's type or
    // show a called value to be one function: name each dispatch the
    // decision resolves and each function a value call reaches, and clean up
    // after any it did.
    while resolve_dispatches(interner, callee, func)
        || match &mut func.kind {
            MirFunctionKind::Bytecode(body) => call_known_functions(interner, body, arity),
            MirFunctionKind::Builtin { .. } => false,
        }
    {
        if let MirFunctionKind::Bytecode(body) = &mut func.kind {
            optimize_body(
                body,
                arity,
                opt,
                (opt >= crate::OptLevel::Two).then_some(&mut *interner),
            );
        }
    }
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        let facts = contract::facts_for(interner, callee);
        settle_type_changes(interner, &facts, body);
    }

    verify_compiled(
        interner,
        contract::Subject::Function {
            callee,
            function: func,
        },
    );
}

/// Apply the dispatch decision to every dispatch of `func`'s body, as
/// optimization does last at every level: each one it resolves is named
/// (`crate::dispatch`). Whether the body changed.
pub fn resolve_dispatches(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
) -> bool {
    let Some(file) = interner.inline_callee_file(callee) else {
        // A `$init` only calls initializers and stores globals.
        return false;
    };
    let frame =
        crate::dispatch::Frame::of(interner.db(), enclosing_function(interner, callee), file);
    match &mut func.kind {
        MirFunctionKind::Bytecode(body) => {
            crate::dispatch::resolve_dispatches(interner, &frame, body)
        }
        MirFunctionKind::Builtin { .. } => false,
    }
}

/// [`verify`], as every compile runs it on every function it produces. MIR
/// that breaks a rule can run as a wrong answer or a crash, so the compile
/// stops there, unless [`crate::CompilerFlags::unsafe_compilation`].
pub(crate) fn verify_compiled<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: contract::Subject<'_>,
) {
    let verified =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(lookup, subject)));
    let Err(panic) = verified else {
        return;
    };
    let broken = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied());
    let Some(broken) = broken else {
        // Not a broken rule: salsa cancels a query by unwinding out of it.
        std::panic::resume_unwind(panic)
    };
    #[expect(
        clippy::print_stderr,
        reason = "the report a compile that stops here leaves"
    )]
    {
        eprintln!("{}", wrong_mir_report(lookup, subject, broken));
    }
    if !lookup.db().compiler_flags().unsafe_compilation {
        std::panic::resume_unwind(panic);
    }
}

/// What the user, often a coding agent, is told of a rule `subject` breaks:
/// that it is no fault of the program, how to go on, and all a report of it
/// needs. A short warning where the compile goes on.
fn wrong_mir_report<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: contract::Subject<'_>,
    broken: &str,
) -> String {
    let db = lookup.db();
    let contract::Subject::Function { callee, function } = subject;
    // A lambda is part of the function it is in.
    let name = callee.root_func().map_or_else(
        || lookup.inline_callee_display_name(callee),
        |fid| lookup.func_display_name(fid),
    );
    let file = lookup.inline_callee_file(callee);
    let declared = file
        .zip(enclosing_function(lookup, callee))
        .map(|(file, function)| {
            let span = baml_compiler2_hir::item_data::function_source_map(db, function).span;
            let (start, end) = (usize::from(span.start()), usize::from(span.end()));
            let text = file.text(db);
            // The line is one that the user can go to, but the text is what was
            // compiled, which a macro can have made.
            let written = usize::from(file.written_range(db, span).start());
            let line = file.written_text(db)[..written].matches('\n').count() + 1;
            (line, &text[start..end])
        });
    let at = match (file, declared) {
        (Some(file), Some((line, _))) => {
            format!(
                " ({}:{line})",
                baml_compiler2_hir::file_package::artifact_source_path(db, file)
            )
        }
        (Some(file), None) => format!(
            " ({})",
            baml_compiler2_hir::file_package::artifact_source_path(db, file)
        ),
        (None, _) => String::new(),
    };
    if db.compiler_flags().unsafe_compilation {
        return format!(
            "warning: internal compiler error in `{name}`{at}: {broken}\n  \
             It is compiled anyway, and can return a wrong result or crash. Please report it: \
             compile without BAML_UNSAFE_COMPILATION to see what to send.\n"
        );
    }
    let source = declared.map_or("not a declared function", |(_, source)| source.trim());
    let mir = crate::pretty::display_function(lookup, callee, function);
    format!(
        "error: internal compiler error in `{name}`{at}

This is a bug in BAML, not in this code.

To go on for now, set BAML_UNSAFE_COMPILATION=1. It makes this error a warning and runs the program anyway. `{name}` can then return a wrong result or crash, so check what it does.

Please report the bug either way: open an issue at https://github.com/BoundaryML/baml/issues/new with everything below, and say what the program does with BAML_UNSAFE_COMPILATION=1. It includes source code, so take out anything private first. `baml mir --function NAME` prints the MIR of another function, if it helps.

---- report ----
BAML {version} on {os} {arch}
Function: `{name}`{at}
Broken rule: {broken}

Source:
```baml
{source}
```

MIR:
```text
{mir}
```
---- end of report ----
",
        version = baml_bcu::COMPILER_VERSION,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        mir = mir.trim(),
    )
}

/// Run the verifier on `subject`: panic on the first broken structural
/// invariant (rules 1 to 16) or [asserted](contract::Rule::is_asserted)
/// contract rule.
pub fn verify<'db>(lookup: &(impl BcuLookup<'db> + ?Sized), subject: contract::Subject<'_>) {
    let db = lookup.db();
    let contract::Subject::Function {
        callee,
        function: func,
    } = subject;
    if let MirFunctionKind::Bytecode(body) = &func.kind {
        let generics = enclosing_function(lookup, callee).map_or_else(Vec::new, |function| {
            baml_compiler2_hir_ty::lower::function_generic_frame(db, function)
        });
        // The checker's type for a declared method's `self`.
        let checked_self = match callee {
            InlineCallee::Func(id) => match lookup.resolve_func(*id) {
                Some(ResolvedFunc::Function(baml_compiler2_hir::loc::DeclRef::Source(
                    function,
                ))) => baml_compiler2_hir_ty::lower::function_signature(db, function)
                    .params
                    .iter()
                    .find(|param| param.name.as_str() == "self")
                    .map(|param| param.ty.clone()),
                _ => None,
            },
            InlineCallee::Inline { .. } | InlineCallee::Synthetic { .. } => None,
        };
        let display_name = lookup.inline_callee_display_name(callee);
        verify_mir(
            lookup,
            body,
            &func.inline_scopes,
            func.arity,
            &generics,
            checked_self.as_ref(),
            &display_name,
        );
    }
    contract::assert_rules(lookup, subject);
}

/// The declared function `callee` is, or the one it was lowered inside.
/// `None` for a global's initializer, a lambda of one, and a `$init`.
pub(crate) fn enclosing_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    lookup.enclosing_function(callee)
}

/// Run the cleanup passes again on a function and every lambda lowered
/// inside it, after a pass that rewrote their bodies.
pub(crate) fn optimize_function_tree(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
    opt: crate::OptLevel,
) {
    optimize_function(interner, callee, func, opt);
    for lambda in &mut func.lambdas {
        let (kind, ordinal) = lambda.synthetic.unwrap_or_else(|| {
            unreachable!("every child lambda in MirFunction::lambdas carries synthetic metadata")
        });
        let child_callee = InlineCallee::Synthetic {
            parent: Box::new(callee.clone()),
            kind,
            ordinal,
        };
        optimize_function_tree(interner, &child_callee, lambda, opt);
    }
}

/// Run all cleanup phases directly on a global initializer's body, before
/// [`crate::lower::lower_global_initializer_direct`] makes it a function and verifies it.
/// No scalar replacement runs on it.
pub(crate) fn optimize_function_body(
    interner: &mut ModuleInterner<'_>,
    body: &mut MirFunctionBody,
    opt: crate::OptLevel,
    file: baml_base::SourceFile,
) {
    // An initializer has no owning function to read class layouts as.
    optimize_body(body, 0, opt, None);
    // Last, as for a function.
    let frame = crate::dispatch::Frame::of(interner.db(), None, file);
    while crate::dispatch::resolve_dispatches(interner, &frame, body)
        || call_known_functions(interner, body, 0)
    {
        optimize_body(body, 0, opt, None);
    }
    let facts = baml_compiler2_hir_ty::facts::Facts::new(interner.db(), BcuLookup::root(interner));
    settle_type_changes(interner, &facts, body);
}

/// Make each `narrow` or `widen` that no longer changes a type a plain
/// use, and each `narrow` of a constant a `widen`: constant propagation can
/// put a constant where a value of a wider type was narrowed or widened,
/// and inlining can instantiate both sides of one at the same type. A copy
/// is never made a `narrow` or `widen` here: every pass that moves a value
/// into a local of another type says which it is.
fn settle_type_changes<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    body: &mut MirFunctionBody,
) {
    use baml_type::normalize::TypeContext;
    for block in 0..body.blocks.len() {
        for index in 0..body.blocks[block].statements.len() {
            let crate::StatementKind::Assign {
                destination,
                value: crate::Rvalue::Narrow(operand) | crate::Rvalue::Widen(operand),
            } = &body.blocks[block].statements[index].kind
            else {
                continue;
            };
            let declared = body.declared();
            let Some(to) = crate::dispatch::place_ty(lookup, declared, destination) else {
                continue;
            };
            let settled = match operand {
                Operand::Constant(constant) => {
                    match contract::constant_fits(lookup, facts, constant, &to) {
                        Some(true) => crate::Rvalue::Use(operand.clone()),
                        Some(false) => crate::Rvalue::Widen(operand.clone()),
                        None => continue,
                    }
                }
                Operand::Copy(_) | Operand::Move(_) => {
                    match crate::dispatch::operand_ty(lookup, declared, operand) {
                        Some(from) if facts.equivalent(from.as_ty(), to.as_ty()) => {
                            crate::Rvalue::Use(operand.clone())
                        }
                        _ => continue,
                    }
                }
            };
            if let crate::StatementKind::Assign { value, .. } =
                &mut body.blocks[block].statements[index].kind
            {
                *value = settled;
            }
        }
    }
}

/// Turn each call through a value that can only be one function constant
/// into a direct call of it, its arguments padded from the call's layout to
/// the function's own: a callee that is the constant, or a local whose one
/// definition is the constant or a copy of another such local. A function
/// with its type arguments baked in is called with them as operands
/// ([`crate::signature::direct_call_operands`]), as a call written in source
/// passes them. A function whose call needs type arguments it does not
/// carry, and a traced call of an I/O function, stay calls through a value.
/// Whether the body changed.
pub(crate) fn call_known_functions<'db>(
    interner: &mut ModuleInterner<'db>,
    body: &mut MirFunctionBody,
    arity: usize,
) -> bool {
    use crate::Constant;
    let db = interner.db();
    let defs = count_local_defs(body);
    let mut definitions: HashMap<Local, Operand> = HashMap::new();
    for statement in body.blocks.iter().flat_map(|block| &block.statements) {
        // A change of type moves the same function value.
        if let crate::StatementKind::Assign {
            destination: Place::Local(local),
            value:
                crate::Rvalue::Use(operand)
                | crate::Rvalue::Narrow(operand)
                | crate::Rvalue::Widen(operand),
        } = &statement.kind
            && local.0 > arity
            && defs[local.0] == 1
            && !body.locals[local.0].is_captured
        {
            definitions.insert(*local, operand.clone());
        }
    }
    let known = |callee: &Operand| -> Option<Operand> {
        let mut operand = callee.clone();
        let mut seen = HashSet::new();
        loop {
            match &operand {
                Operand::Constant(Constant::Function(_) | Constant::GenericFunction { .. }) => {
                    return Some(operand);
                }
                Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))
                    if seen.insert(*local) =>
                {
                    operand = definitions.get(local)?.clone();
                }
                _ => return None,
            }
        }
    };
    // The function and the type arguments it carries.
    let rewrites: Vec<(
        usize,
        crate::FuncId,
        baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
        Vec<crate::RealizedTy>,
    )> = body
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            let Some(Terminator::CallValue {
                callee, has_trace, ..
            }) = &block.terminator
            else {
                return None;
            };
            let (func_id, type_args) = match known(callee)? {
                Operand::Constant(Constant::Function(func_id)) => (func_id, Vec::new()),
                Operand::Constant(Constant::GenericFunction { func, type_args }) => {
                    (func, type_args)
                }
                _ => unreachable!("a known callee is a function constant"),
            };
            let function = interner.resolve_function_ref(func_id)?;
            let frame = baml_compiler2_hir_ty::callable::callable_generic_frame(db, function)
                .params
                .len();
            (type_args.len() == frame
                && crate::signature::may_call_directly(db, function, *has_trace))
            .then_some((index, func_id, function, type_args))
        })
        .collect();
    for (index, func_id, function, type_args) in &rewrites {
        let Some(Terminator::CallValue {
            has_trace,
            layout,
            args,
            destination,
            target,
            unwind,
            ..
        }) = body.blocks[*index].terminator.take()
        else {
            unreachable!("a value call was found here")
        };
        let type_args = type_args
            .iter()
            .map(|ty| {
                let local = Local(body.locals.len());
                body.locals.push(crate::LocalDecl {
                    name: None,
                    ty: crate::RuntimeTy::type_type(),
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                });
                body.blocks[*index].statements.push(crate::Statement {
                    kind: crate::StatementKind::Assign {
                        destination: Place::Local(local),
                        value: crate::Rvalue::LoadType {
                            template: crate::TyTemplate::from(ty.clone()),
                            scoped_ty: None,
                        },
                    },
                    span: None,
                });
                Operand::Copy(Place::Local(local))
            })
            .collect();
        let callee = Operand::Constant(Constant::Function(*func_id));
        let values =
            crate::dispatch::arguments_for_callee(db, *function, &args, Some(&layout), has_trace);
        let (args, ntypeargs) =
            crate::signature::direct_call_operands(interner, &callee, type_args, values);
        // The function may return `never` where the value's type does not.
        let (destination, target) = crate::dispatch::never_continuation(
            interner,
            body,
            BlockId(*index),
            *function,
            destination,
            target,
        );
        body.blocks[*index].terminator = Some(Terminator::Call {
            has_trace,
            callee,
            args,
            ntypeargs,
            destination,
            target,
            unwind,
        });
    }
    !rewrites.is_empty()
}

/// Whether `terminator` calls an I/O function, a suspension point.
pub(super) fn calls_io_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    terminator: &Terminator,
) -> bool {
    matches!(
        terminator,
        Terminator::Call {
            callee: Operand::Constant(crate::Constant::Function(callee)),
            ..
        } if lookup
            .resolve_function_ref(*callee)
            .is_some_and(|function| crate::is_io_function(lookup.db(), function))
    )
}

fn optimize_body(
    body: &mut MirFunctionBody,
    arity: usize,
    opt: crate::OptLevel,
    mut interner: Option<&mut ModuleInterner<'_>>,
) {
    loop {
        let size = |body: &MirFunctionBody| {
            (
                body.blocks.len(),
                body.locals.len(),
                body.blocks
                    .iter()
                    .map(|b| b.statements.len())
                    .sum::<usize>(),
            )
        };
        let before = size(body);
        eliminate_dead_blocks(body);
        merge_passthrough_blocks(body);
        if opt >= crate::OptLevel::Two {
            values::fold_constants(body, arity);
            eliminate_dead_blocks(body);
            if let Some(interner) = interner.as_deref_mut() {
                scalar_replace::run(interner, body, arity);
            }
        }
        effects::remove_trivial_drops(body);
        values::eliminate_dead_stores(body, arity, opt);
        propagate_copies(body, arity);
        simplify_keep_alives(body, arity);
        eliminate_dead_locals(body, arity);
        merge_passthrough_blocks(body);
        if before == size(body) {
            break;
        }
    }
    if opt >= crate::OptLevel::Two {
        redundancy::optimize(body, arity, interner.as_deref());
    }
    if opt >= crate::OptLevel::One {
        values::materialize_operand_prefixes(body);
    }
    reorder_blocks_rpo(body);
}

// ============================================================================
// Phase 1: Dead block elimination
// ============================================================================

/// Phase 1: Remove unreachable blocks via BFS from entry.
fn eliminate_dead_blocks(body: &mut MirFunctionBody) {
    // BFS to find all reachable blocks. A block's handler is reachable from
    // it: a throw or panic anywhere in the block lands there.
    let mut reachable = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(body.entry);
    reachable.insert(body.entry);

    while let Some(block_id) = queue.pop_front() {
        let block = &body.blocks[block_id.0];
        let successors = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind);
        for succ in successors {
            if reachable.insert(succ) {
                queue.push_back(succ);
            }
        }
    }

    // If all blocks are reachable, nothing to do
    if reachable.len() == body.blocks.len() {
        return;
    }

    // Build old -> new BlockId mapping (only reachable blocks, preserving order)
    let mut old_to_new: Vec<Option<BlockId>> = vec![None; body.blocks.len()];
    let mut new_blocks: Vec<BasicBlock> = Vec::new();
    for block in &body.blocks {
        if reachable.contains(&block.id) {
            let new_id = BlockId(new_blocks.len());
            old_to_new[block.id.0] = Some(new_id);
            let mut new_block = block.clone();
            new_block.id = new_id;
            new_blocks.push(new_block);
        }
    }

    // Rewrite all BlockId references in terminators and handler edges
    for block in &mut new_blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        rewrite_handler_refs(block, &old_to_new);
    }

    // Rewrite entry block
    body.entry = old_to_new[body.entry.0].expect("entry block must be reachable");

    body.blocks = new_blocks;
}

/// Rewrite all `BlockId` references in a terminator using old->new mapping.
fn rewrite_block_ids_in_terminator(term: &mut Terminator, map: &[Option<BlockId>]) {
    let remap = |id: &mut BlockId| {
        *id = map[id.0].expect("successor block must be reachable");
    };

    match term {
        Terminator::Goto { target } => remap(target),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            remap(then_block);
            remap(else_block);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                remap(target);
            }
            remap(otherwise);
        }
        Terminator::Return => {}
        Terminator::Unreachable => {}
        Terminator::Spawn { resume, .. } => remap(resume),
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::HeapCall { target, unwind, .. } => {
            remap(target);
            if let Some(u) = unwind {
                remap(u);
            }
        }
        Terminator::Throw { .. } | Terminator::Rethrow { .. } => {}
    }
}

/// Rewrite a block's handler edges using an old->new mapping. A handler some
/// kept block unwinds to, or is handling, is reachable from that block, so it
/// is kept too.
fn rewrite_handler_refs(block: &mut BasicBlock, map: &[Option<BlockId>]) {
    let remap = |handler: BlockId| {
        map[handler.0].unwrap_or_else(|| {
            unreachable!("{handler:?} is a handler of a kept block but was removed")
        })
    };
    block.unwind = block.unwind.map(remap);
    block.handling = block.handling.map(remap);
}

// ============================================================================
// Phase 1b: Passthrough block merging
// ============================================================================

/// Rewrite all `BlockId` references in a terminator using a `HashMap` redirect map.
fn rewrite_block_ids_in_terminator_with_map(
    term: &mut Terminator,
    map: &HashMap<BlockId, BlockId>,
) {
    let remap = |id: &mut BlockId| {
        if let Some(&new_id) = map.get(id) {
            *id = new_id;
        }
    };

    match term {
        Terminator::Goto { target } => remap(target),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            remap(then_block);
            remap(else_block);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                remap(target);
            }
            remap(otherwise);
        }
        Terminator::Return => {}
        Terminator::Unreachable => {}
        Terminator::Spawn { resume, .. } => remap(resume),
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::HeapCall { target, unwind, .. } => {
            remap(target);
            if let Some(u) = unwind {
                remap(u);
            }
        }
        Terminator::Throw { .. } | Terminator::Rethrow { .. } => {}
    }
}

/// Merge passthrough blocks: blocks with no statements and a single Goto terminator
/// are eliminated by redirecting all references to them to their target.
fn merge_passthrough_blocks(body: &mut MirFunctionBody) {
    // Step 1: identify passthrough blocks (empty statements + Goto terminator)
    let mut redirect: HashMap<BlockId, BlockId> = HashMap::new();
    for block in &body.blocks {
        if !block.statements.is_empty() {
            continue;
        }
        if let Some(Terminator::Goto { target }) = &block.terminator {
            // Neither the entry block nor a handler is redirected: the VM
            // lands in a handler with its error slots, which the target may
            // not share.
            if block.id != body.entry && block.landing.is_none() {
                redirect.insert(block.id, *target);
            }
        }
    }

    if redirect.is_empty() {
        return;
    }

    // Step 2: resolve chains (A→B→C becomes A→C)
    let mut resolved: HashMap<BlockId, BlockId> = HashMap::new();
    for &src in redirect.keys() {
        let mut target = redirect[&src];
        let mut visited = HashSet::new();
        visited.insert(src);
        while let Some(&next) = redirect.get(&target) {
            if !visited.insert(target) {
                break; // cycle detected, stop
            }
            target = next;
        }
        resolved.insert(src, target);
    }

    // Step 3: rewrite all terminators
    for block in &mut body.blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator_with_map(term, &resolved);
        }
    }

    // Handler edges need no rewrite: a handler is never redirected, and a
    // redirected passthrough block is empty, so its own handler protects no
    // instruction.

    // Step 5: entry block redirect (shouldn't happen since we excluded it, but be safe)
    if let Some(&new_entry) = resolved.get(&body.entry) {
        body.entry = new_entry;
    }

    // Step 6: re-run dead block elimination to compact
    eliminate_dead_blocks(body);
}

// ============================================================================
// Phase 2a: Copy propagation
// ============================================================================

/// Collect reads in positions that require a `Place` rather than an `Operand`.
///
/// This includes locals used as `Place::Local` bases of field/index projections
/// and locals used as the `index` field of `Place::Index`, as well as direct
/// place reads such as `Len(local)`. A constant cannot replace these reads.
fn collect_place_bound_locals(body: &MirFunctionBody) -> HashSet<Local> {
    fn scan_place(p: &Place, set: &mut HashSet<Local>) {
        match p {
            Place::Local(_) => {}
            Place::Capture(_) => {}
            // The local behind a deref can't be replaced with a constant.
            Place::Deref(cell) => set.extend(cell.local()),
            Place::Field { base, .. } => {
                // The base local of a field projection can't be replaced with a constant.
                if let Place::Local(l) = base.as_ref() {
                    set.insert(*l);
                }
                scan_place(base, set);
            }
            Place::Index { base, index, .. } => {
                set.insert(*index);
                if let Place::Local(l) = base.as_ref() {
                    set.insert(*l);
                }
                scan_place(base, set);
            }
        }
    }

    fn scan_place_read(p: &Place, set: &mut HashSet<Local>) {
        if let Place::Local(local) = p {
            set.insert(*local);
        }
        scan_place(p, set);
    }

    fn scan_operand(op: &Operand, set: &mut HashSet<Local>) {
        match op {
            Operand::Copy(p) | Operand::Move(p) => scan_place(p, set),
            Operand::Constant(_) => {}
        }
    }

    fn scan_rvalue(rv: &crate::Rvalue, set: &mut HashSet<Local>) {
        match rv {
            crate::Rvalue::Use(op) | crate::Rvalue::Narrow(op) | crate::Rvalue::Widen(op) => {
                scan_operand(op, set);
            }
            crate::Rvalue::BinaryOp { left, right, .. } => {
                scan_operand(left, set);
                scan_operand(right, set);
            }
            crate::Rvalue::UnaryOp { operand, .. } | crate::Rvalue::Convert { operand, .. } => {
                scan_operand(operand, set);
            }
            crate::Rvalue::Uint8Array(_) => {}
            crate::Rvalue::Array(_, elems) | crate::Rvalue::ConcatStrings(elems) => {
                for e in elems {
                    scan_operand(e, set);
                }
            }
            crate::Rvalue::Map(_, _, entries) => {
                for (k, v) in entries {
                    scan_operand(k, set);
                    scan_operand(v, set);
                }
            }
            crate::Rvalue::Aggregate { fields, .. } => {
                for f in fields {
                    scan_operand(f, set);
                }
            }
            crate::Rvalue::Discriminant(p)
            | crate::Rvalue::TypeTag(p)
            | crate::Rvalue::Len(p)
            | crate::Rvalue::IsOmitted(p)
            | crate::Rvalue::Take(p) => {
                scan_place_read(p, set);
            }
            crate::Rvalue::IsType { operand, .. }
            | crate::Rvalue::IsTypeTag { operand, .. }
            | crate::Rvalue::SatisfiesBound { ty: operand, .. } => {
                scan_operand(operand, set);
            }
            crate::Rvalue::MakeClosure { captures, .. } => {
                for cap in captures {
                    scan_operand(cap, set);
                }
            }
            crate::Rvalue::MakeVirtualFunction { type_args, .. } => {
                for arg in type_args {
                    scan_operand(arg, set);
                }
            }
            crate::Rvalue::Heap { args, .. } => {
                for arg in args {
                    scan_operand(arg, set);
                }
            }
            crate::Rvalue::MakeBoundMethod { receiver, .. }
            | crate::Rvalue::MakeVirtualBoundMethod { receiver, .. }
            | crate::Rvalue::VirtualFieldAccess { receiver, .. } => {
                scan_operand(receiver, set);
            }
            crate::Rvalue::MakeGenericFunctionFromValue { value, .. } => {
                scan_operand(value, set);
            }
            crate::Rvalue::LoadType { .. }
            | crate::Rvalue::TraceHookSettings { .. }
            | crate::Rvalue::Site(_)
            | crate::Rvalue::PackageConst(_)
            | crate::Rvalue::MakeGenericFunction { .. } => {
                // LoadType takes no local operands.
            }
        }
    }

    let mut set = HashSet::new();

    for block in &body.blocks {
        for stmt in &block.statements {
            match &stmt.kind {
                crate::StatementKind::Assign { destination, value } => {
                    scan_place(destination, &mut set);
                    scan_rvalue(value, &mut set);
                }
                crate::StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    scan_operand(receiver, &mut set);
                    scan_operand(value, &mut set);
                }
                crate::StatementKind::StoreGlobal { value, .. } => scan_operand(value, &mut set),
                crate::StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        scan_operand(arg, &mut set);
                    }
                }
                crate::StatementKind::Drop(p) => scan_place_read(p, &mut set),
                // Exhaustive for the same reason the substitution walk is: a
                // projected operand missed here lets copy propagation pick a
                // constant for a local that `apply_subst_to_place_locals` then
                // declines to write into the `Local`-typed position, while the
                // defining assignment is dropped regardless — leaving the
                // projection pointing at a local nothing defines.
                crate::StatementKind::FreshCell { .. } | crate::StatementKind::Nop => {}
            }
        }
        if let Some(term) = &block.terminator {
            match term {
                Terminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                }
                | Terminator::CallValue {
                    callee,
                    args,
                    destination,
                    ..
                } => {
                    scan_operand(callee, &mut set);
                    for a in args {
                        scan_operand(a, &mut set);
                    }

                    scan_place(destination, &mut set);
                }
                Terminator::VirtualCall {
                    args, destination, ..
                } => {
                    // No callee operand: the method is resolved at runtime from
                    // `iface` (a type template, not a value local).
                    for a in args {
                        scan_operand(a, &mut set);
                    }

                    scan_place(destination, &mut set);
                }
                Terminator::HeapCall {
                    type_args,
                    args,
                    destination,
                    ..
                } => {
                    for ta in type_args {
                        scan_operand(ta, &mut set);
                    }
                    for a in args {
                        scan_operand(a, &mut set);
                    }
                    scan_place(destination, &mut set);
                }
                Terminator::Spawn { plan, future, .. } => {
                    scan_operand(plan, &mut set);
                    scan_place(future, &mut set);
                }
                Terminator::Branch { condition, .. } => scan_operand(condition, &mut set),
                Terminator::NarrowBind {
                    source,
                    destination,
                    ..
                } => {
                    scan_operand(source, &mut set);
                    scan_place(&Place::Local(*destination), &mut set);
                }
                Terminator::Switch { discriminant, .. } => {
                    scan_operand(discriminant, &mut set);
                }
                Terminator::Throw { value } => {
                    scan_operand(value, &mut set);
                }
                Terminator::Rethrow { value, context } => {
                    scan_operand(value, &mut set);
                    scan_operand(context, &mut set);
                }
                Terminator::Await {
                    future,
                    destination,
                    ..
                } => {
                    // The awaited place can be a `Place::Index` (e.g.
                    // `await xs[_i]`): its index local is typed `Local` in the
                    // bytecode and cannot be rewritten to a constant.
                    scan_place_read(future, &mut set);
                    scan_place(destination, &mut set);
                }
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            }
        }
    }

    set
}

/// Count definition sites for each local across all blocks: assignments,
/// terminator destinations, and the runtime's write of a handler's error and
/// context locals when it lands there.
///
/// A local is "single-definition" if it has exactly one of these. Locals
/// defined in multiple branches (e.g., a temp that is assigned in both arms of
/// an if-else) have a count > 1 and must not be constant-propagated; neither
/// may a catch binding the handler body reassigns.
fn count_local_defs(body: &MirFunctionBody) -> Vec<usize> {
    let mut defs = vec![0usize; body.locals.len()];
    for (_, landing) in body.handlers() {
        defs[landing.error_local.0] += 1;
        defs[landing.context_local.0] += 1;
    }

    for block in &body.blocks {
        for stmt in &block.statements {
            if let crate::StatementKind::Assign { destination, .. } = &stmt.kind {
                // Capture-rooted places have no local definition to count.
                if let Some(local) = destination.base_local() {
                    defs[local.0] += 1;
                }
            }
        }
        // Terminator destinations also count as definitions.
        if let Some(dest) = match &block.terminator {
            Some(Terminator::NarrowBind { destination, .. }) => Some(*destination),
            Some(
                Terminator::Call { destination, .. }
                | Terminator::CallValue { destination, .. }
                | Terminator::VirtualCall { destination, .. }
                | Terminator::Await { destination, .. }
                | Terminator::HeapCall { destination, .. },
            ) => destination.base_local(),
            Some(Terminator::Spawn { future, .. }) => future.base_local(),
            _ => None,
        } {
            defs[dest.0] += 1;
        }
    }

    defs
}

fn count_local_uses(body: &MirFunctionBody) -> Vec<usize> {
    let mut uses = vec![0usize; body.locals.len()];

    for block in &body.blocks {
        for stmt in &block.statements {
            count_in_statement(stmt, &mut uses);
        }
        if let Some(term) = &block.terminator {
            count_in_terminator(term, &mut uses);
        }
    }

    // Count uses in handler landings' error locals (VM writes into these slots).
    for (_, local) in body.unwind_error_locals() {
        uses[local.0] += 1;
    }

    // The VM also writes the caught error's `baml.errors.Context` into the
    // context slot, and the BEP-042 cause-chain pre-walk reads it from an
    // *enclosing* handler — a use the static analysis can't see. Keep it alive
    // even when no binding or rethrow reads it.
    for (_, landing) in body.handlers() {
        uses[landing.context_local.0] += 1;
    }

    uses
}

fn count_in_place(p: &Place, uses: &mut [usize]) {
    let mut cur = p;
    loop {
        match cur {
            Place::Local(l) => {
                uses[l.0] += 1;
                break;
            }
            Place::Capture(_) => {
                // Captures have no local base — nothing to count.
                break;
            }
            Place::Deref(cell) => {
                if let Some(local) = cell.local() {
                    uses[local.0] += 1;
                }
                break;
            }
            Place::Field { base, .. } => cur = base,
            Place::Index { base, index, .. } => {
                uses[index.0] += 1;
                cur = base;
            }
        }
    }
}

fn count_in_operand(op: &Operand, uses: &mut [usize]) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => count_in_place(p, uses),
        Operand::Constant(_) => {}
    }
}

fn count_in_rvalue(rv: &crate::Rvalue, uses: &mut [usize]) {
    match rv {
        crate::Rvalue::Use(op) | crate::Rvalue::Narrow(op) | crate::Rvalue::Widen(op) => {
            count_in_operand(op, uses);
        }
        crate::Rvalue::BinaryOp { left, right, .. } => {
            count_in_operand(left, uses);
            count_in_operand(right, uses);
        }
        crate::Rvalue::UnaryOp { operand, .. } | crate::Rvalue::Convert { operand, .. } => {
            count_in_operand(operand, uses);
        }
        crate::Rvalue::Uint8Array(_) => {}
        crate::Rvalue::Array(_, elems) | crate::Rvalue::ConcatStrings(elems) => {
            for e in elems {
                count_in_operand(e, uses);
            }
        }
        crate::Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                count_in_operand(k, uses);
                count_in_operand(v, uses);
            }
        }
        crate::Rvalue::Aggregate { fields, .. } => {
            for f in fields {
                count_in_operand(f, uses);
            }
        }
        crate::Rvalue::Discriminant(p) => count_in_place(p, uses),
        crate::Rvalue::TypeTag(p) => count_in_place(p, uses),
        crate::Rvalue::Len(p) => count_in_place(p, uses),
        crate::Rvalue::IsOmitted(p) | crate::Rvalue::Take(p) => count_in_place(p, uses),
        crate::Rvalue::IsType { operand, .. }
        | crate::Rvalue::IsTypeTag { operand, .. }
        | crate::Rvalue::SatisfiesBound { ty: operand, .. } => {
            count_in_operand(operand, uses);
        }
        crate::Rvalue::MakeClosure { captures, .. } => {
            for cap in captures {
                count_in_operand(cap, uses);
            }
        }
        crate::Rvalue::MakeVirtualFunction { type_args, .. } => {
            for arg in type_args {
                count_in_operand(arg, uses);
            }
        }
        crate::Rvalue::Heap { args, .. } => {
            for arg in args {
                count_in_operand(arg, uses);
            }
        }
        crate::Rvalue::MakeBoundMethod { receiver, .. }
        | crate::Rvalue::MakeVirtualBoundMethod { receiver, .. }
        | crate::Rvalue::VirtualFieldAccess { receiver, .. } => {
            count_in_operand(receiver, uses);
        }
        crate::Rvalue::MakeGenericFunctionFromValue { value, .. } => {
            count_in_operand(value, uses);
        }
        crate::Rvalue::LoadType { .. }
        | crate::Rvalue::TraceHookSettings { .. }
        | crate::Rvalue::Site(_)
        | crate::Rvalue::PackageConst(_)
        | crate::Rvalue::MakeGenericFunction { .. } => {
            // No local operands.
        }
    }
}

fn count_in_statement(stmt: &crate::Statement, uses: &mut [usize]) {
    match &stmt.kind {
        crate::StatementKind::Assign { destination, value } => {
            // Count the destination place (for field/index projections)
            // but NOT for plain Local — that's a def, not a use.
            // Place::Capture is a store through a cell — the capture index is
            // not a local, so no local use to count here.
            if !matches!(destination, Place::Local(_) | Place::Capture(_)) {
                count_in_place(destination, uses);
            }
            count_in_rvalue(value, uses);
        }
        crate::StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            count_in_operand(receiver, uses);
            count_in_operand(value, uses);
        }
        crate::StatementKind::StoreGlobal { value, .. } => count_in_operand(value, uses),
        crate::StatementKind::Drop(p) => count_in_place(p, uses),
        crate::StatementKind::FreshCell { local, .. } => {
            uses[local.0] += 1;
        }
        crate::StatementKind::Nop => {}
        crate::StatementKind::Intrinsic { args, .. } => {
            for arg in args {
                count_in_operand(arg, uses);
            }
        }
    }
}

fn count_in_terminator(term: &Terminator, uses: &mut [usize]) {
    // For terminator destination places (Call::destination, Await::destination):
    // these are writes, so don't count plain Local destinations. But if the
    // destination is a projection (Field/Index), the base local IS being read
    // (partial update), so count it.
    let count_dest_place = |p: &Place, uses: &mut [usize]| {
        if !matches!(p, Place::Local(_) | Place::Capture(_)) {
            count_in_place(p, uses);
        }
    };

    match term {
        Terminator::Branch { condition, .. } => count_in_operand(condition, uses),
        Terminator::NarrowBind { source, .. } => count_in_operand(source, uses),
        Terminator::Switch { discriminant, .. } => count_in_operand(discriminant, uses),
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => {
            count_in_operand(callee, uses);
            for arg in args {
                count_in_operand(arg, uses);
            }

            count_dest_place(destination, uses);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            // No callee operand — the method is resolved at runtime from `iface`.
            for arg in args {
                count_in_operand(arg, uses);
            }

            count_dest_place(destination, uses);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for ta in type_args {
                count_in_operand(ta, uses);
            }
            for arg in args {
                count_in_operand(arg, uses);
            }
            count_dest_place(destination, uses);
        }
        Terminator::Spawn { plan, future, .. } => {
            count_in_operand(plan, uses);
            count_dest_place(future, uses);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            // future is a READ — the future handle being consumed
            count_in_place(future, uses);
            // destination is a write
            count_dest_place(destination, uses);
        }
        Terminator::Throw { value } => {
            count_in_operand(value, uses);
        }
        Terminator::Rethrow { value, context } => {
            count_in_operand(value, uses);
            count_in_operand(context, uses);
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

/// Phase 2a: Propagate trivial copies and single-use constants.
fn propagate_copies(body: &mut MirFunctionBody, arity: usize) {
    propagate_block_param_copies(body, arity);
    // Build substitution map: Local -> replacement Operand
    let uses = count_local_uses(body);
    let defs = count_local_defs(body);
    let place_bound = collect_place_bound_locals(body);
    let mut subst: HashMap<Local, Operand> = HashMap::new();

    // Scan for copy-of-param: `_X = copy _Y` where Y is a param (1..=arity)
    // and single-use constants: `_X = const V` where X is used exactly once.
    //
    // SAFETY: Only propagate unnamed locals (compiler temporaries from
    // lower_to_operand / builder.temp()). Named locals (user variables from
    // AstStmt::Let) can be reassigned via AstStmt::Assign or AstStmt::AssignOp,
    // making propagation unsound.
    //
    // We additionally require defs[dest] == 1 to guard against phi-like temps
    // that are assigned in multiple branches (e.g., the result temp of an
    // if-else used directly as an arithmetic operand). Such temps have a
    // single use-site but two definition-sites; propagating the last-seen
    // constant would silently use the wrong branch value.
    for block in &body.blocks {
        for stmt in &block.statements {
            if let crate::StatementKind::Assign {
                destination: Place::Local(dest),
                value: crate::Rvalue::Use(operand),
            } = &stmt.kind
            {
                // Skip named locals — they may be reassigned
                if body.locals[dest.0].name.is_some() {
                    continue;
                }

                // A captured local's slot holds its cell pointer, written only
                // by `FreshCell`; a value store goes through `Deref`.
                debug_assert!(
                    !body.locals[dest.0].is_captured,
                    "bare store to captured {dest}"
                );

                // Skip locals with multiple definition sites (phi-like).
                if defs[dest.0] != 1 {
                    continue;
                }

                match operand {
                    Operand::Copy(Place::Local(src))
                        if src.0 >= 1
                            && src.0 <= arity
                            && defs[src.0] == 0
                            && !place_bound.contains(dest) =>
                    {
                        // A bare captured parameter would be its cell pointer,
                        // which no `Use` reads.
                        debug_assert!(
                            !body.locals[src.0].is_captured,
                            "bare read of captured {src}"
                        );
                        // Copy of param — substitute. Skip locals that appear
                        // as a Place::Index index, since removing the copy would
                        // leave the destination Place referencing a dead local.
                        subst.insert(*dest, Operand::Copy(Place::Local(*src)));
                    }
                    Operand::Constant(c) if uses[dest.0] == 1 && !place_bound.contains(dest) => {
                        // Only erase the definition when every read can accept
                        // the constant substitution, including direct Place reads.
                        subst.insert(*dest, Operand::Constant(c.clone()));
                    }
                    _ => {}
                }
            }
        }
    }

    if subst.is_empty() {
        return;
    }

    // Resolve transitive chains: if _3 -> copy _1 and _4 -> copy _3,
    // follow the chain so _4 -> copy _1 directly.
    let keys: Vec<Local> = subst.keys().copied().collect();
    for key in keys {
        let mut resolved = subst[&key].clone();
        loop {
            if let Operand::Copy(Place::Local(src)) = &resolved {
                if let Some(next) = subst.get(src) {
                    resolved = next.clone();
                    continue;
                }
            }
            break;
        }
        subst.insert(key, resolved);
    }

    // Apply substitutions to all operands across all blocks
    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            apply_subst_to_statement(stmt, &subst);
        }
        if let Some(term) = &mut block.terminator {
            apply_subst_to_terminator(term, &subst);
        }
    }

    // Remove the dead assignment statements (where dest is in subst)
    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            if let crate::StatementKind::Assign {
                destination: Place::Local(dest),
                ..
            } = &stmt.kind
            {
                !subst.contains_key(dest)
            } else {
                true
            }
        });
    }
}

/// Extend parameter-copy propagation to reassigned parameters within a block,
/// up to the next write to either slot. A defaulted parameter's value is the
/// local its `take` writes, which counts as the parameter here. Other values
/// are left for stackification: substituting their temporaries can destroy
/// profitable single-use carry chains.
fn propagate_block_param_copies(body: &mut MirFunctionBody, arity: usize) {
    let defs = count_local_defs(body);
    let taken: HashSet<Local> = body
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match &statement.kind {
            crate::StatementKind::Assign {
                destination: Place::Local(local),
                value: crate::Rvalue::Take(_),
            } => Some(*local),
            _ => None,
        })
        .collect();
    for block in &mut body.blocks {
        let mut copies = HashMap::new();
        for statement in &mut block.statements {
            apply_subst_to_statement(statement, &copies);
            let destination = match &statement.kind {
                crate::StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                }
                | crate::StatementKind::FreshCell { local, .. } => *local,
                _ => continue,
            };
            copies.retain(|local, value| {
                *local != destination
                    && !matches!(value, Operand::Copy(Place::Local(source)) if *source == destination)
            });
            if let crate::StatementKind::Assign {
                value:
                    crate::Rvalue::Use(
                        Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
                    ),
                ..
            } = &statement.kind
                && *source != destination
                && ((1..=arity).contains(&source.0) || taken.contains(source))
                && defs[source.0] > 0
                && body.locals[destination.0].name.is_none()
            {
                debug_assert!(
                    !body.locals[destination.0].is_captured && !body.locals[source.0].is_captured,
                    "bare value access of a captured local"
                );
                copies.insert(destination, Operand::copy_local(*source));
            }
        }
        if let Some(terminator) = &mut block.terminator {
            apply_subst_to_terminator(terminator, &copies);
        }
    }
}

fn apply_subst_to_operand(op: &mut Operand, subst: &HashMap<Local, Operand>) {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            // Plain local — replace the entire operand if in subst
            if let Some(new_op) = subst.get(l).cloned() {
                *op = new_op;
            }
        }
        Operand::Copy(p) | Operand::Move(p) => {
            // Projection (Field/Index) — substitute locals within the place.
            // e.g. `copy _5.0` where `_5 -> copy _1` becomes `copy _1.0`.
            apply_subst_to_place_locals(p, subst);
        }
        Operand::Constant(_) => {}
    }
}

/// Substitute all Local references within a place using the subst map.
/// Only substitutes when the substitution maps to a plain-local operand
/// (i.e., `copy _Y`), since projecting through a constant is not meaningful.
fn apply_subst_to_place_locals(p: &mut Place, subst: &HashMap<Local, Operand>) {
    match p {
        Place::Local(l) => {
            // Substitute bare local if it maps to another local
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(l)
            {
                *l = *new_l;
            }
        }
        Place::Capture(_) => {
            // Captures are indexed into the closure's capture array — no local to substitute.
        }
        Place::Deref(cell) => {
            // A cell's local is a captured local's pointer, never substituted:
            // copy propagation only ever maps uncaptured temps.
            if let Some(local) = cell.local() {
                debug_assert!(!subst.contains_key(&local), "substituting captured {local}");
            }
        }
        Place::Field { base, .. } => {
            apply_subst_to_place_locals(base, subst);
        }
        Place::Index { base, index, .. } => {
            // Substitute the index local if it maps to a plain local
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(index).cloned()
            {
                *index = new_l;
            }
            apply_subst_to_place_locals(base, subst);
        }
    }
}

fn apply_subst_to_rvalue(rv: &mut crate::Rvalue, subst: &HashMap<Local, Operand>) {
    match rv {
        crate::Rvalue::Use(op) | crate::Rvalue::Narrow(op) | crate::Rvalue::Widen(op) => {
            apply_subst_to_operand(op, subst);
        }
        crate::Rvalue::BinaryOp { left, right, .. } => {
            apply_subst_to_operand(left, subst);
            apply_subst_to_operand(right, subst);
        }
        crate::Rvalue::UnaryOp { operand, .. } | crate::Rvalue::Convert { operand, .. } => {
            apply_subst_to_operand(operand, subst);
        }
        crate::Rvalue::Uint8Array(_) => {}
        crate::Rvalue::Array(_, elems) | crate::Rvalue::ConcatStrings(elems) => {
            for e in elems {
                apply_subst_to_operand(e, subst);
            }
        }
        crate::Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                apply_subst_to_operand(k, subst);
                apply_subst_to_operand(v, subst);
            }
        }
        crate::Rvalue::Aggregate { fields, .. } => {
            for f in fields {
                apply_subst_to_operand(f, subst);
            }
        }
        crate::Rvalue::Discriminant(p)
        | crate::Rvalue::TypeTag(p)
        | crate::Rvalue::Len(p)
        | crate::Rvalue::IsOmitted(p)
        | crate::Rvalue::Take(p) => {
            apply_subst_to_place_locals(p, subst);
        }
        crate::Rvalue::IsType { operand, .. }
        | crate::Rvalue::IsTypeTag { operand, .. }
        | crate::Rvalue::SatisfiesBound { ty: operand, .. } => {
            apply_subst_to_operand(operand, subst);
        }
        crate::Rvalue::MakeClosure { captures, .. } => {
            for cap in captures {
                apply_subst_to_operand(cap, subst);
            }
        }
        crate::Rvalue::MakeVirtualFunction { type_args, .. } => {
            for arg in type_args {
                apply_subst_to_operand(arg, subst);
            }
        }
        crate::Rvalue::Heap { args, .. } => {
            for arg in args {
                apply_subst_to_operand(arg, subst);
            }
        }
        crate::Rvalue::MakeBoundMethod { receiver, .. }
        | crate::Rvalue::MakeVirtualBoundMethod { receiver, .. }
        | crate::Rvalue::VirtualFieldAccess { receiver, .. } => {
            apply_subst_to_operand(receiver, subst);
        }
        crate::Rvalue::MakeGenericFunctionFromValue { value, .. } => {
            apply_subst_to_operand(value, subst);
        }
        crate::Rvalue::LoadType { .. }
        | crate::Rvalue::TraceHookSettings { .. }
        | crate::Rvalue::Site(_)
        | crate::Rvalue::PackageConst(_)
        | crate::Rvalue::MakeGenericFunction { .. } => {
            // No local operands — nothing to substitute.
        }
    }
}

fn apply_subst_to_statement(stmt: &mut crate::Statement, subst: &HashMap<Local, Operand>) {
    match &mut stmt.kind {
        crate::StatementKind::Assign { value, .. } => {
            apply_subst_to_rvalue(value, subst);
        }
        crate::StatementKind::Intrinsic { args, .. } => {
            for arg in args {
                apply_subst_to_operand(arg, subst);
            }
        }
        crate::StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            apply_subst_to_operand(receiver, subst);
            apply_subst_to_operand(value, subst);
        }
        crate::StatementKind::StoreGlobal { value, .. } => apply_subst_to_operand(value, subst),
        // Deliberately exhaustive over operand-carrying kinds: a statement whose
        // operands are missed here keeps referring to a local that copy
        // propagation has already retired, and the emitter then loads a slot
        // nothing ever stored to.
        crate::StatementKind::Drop(_)
        | crate::StatementKind::FreshCell { .. }
        | crate::StatementKind::Nop => {}
    }
}

fn apply_subst_to_terminator(term: &mut Terminator, subst: &HashMap<Local, Operand>) {
    match term {
        Terminator::Branch { condition, .. } => apply_subst_to_operand(condition, subst),
        Terminator::NarrowBind { source, .. } => apply_subst_to_operand(source, subst),
        Terminator::Switch { discriminant, .. } => apply_subst_to_operand(discriminant, subst),
        Terminator::Call { callee, args, .. } | Terminator::CallValue { callee, args, .. } => {
            apply_subst_to_operand(callee, subst);
            for arg in args {
                apply_subst_to_operand(arg, subst);
            }
        }
        Terminator::VirtualCall { args, .. } => {
            // No callee operand — only the value args are substituted.
            for arg in args {
                apply_subst_to_operand(arg, subst);
            }
        }
        Terminator::HeapCall {
            type_args, args, ..
        } => {
            for ta in type_args {
                apply_subst_to_operand(ta, subst);
            }
            for arg in args {
                apply_subst_to_operand(arg, subst);
            }
        }
        Terminator::Spawn { plan, .. } => apply_subst_to_operand(plan, subst),
        Terminator::Throw { value } => {
            apply_subst_to_operand(value, subst);
        }
        Terminator::Rethrow { value, context } => {
            apply_subst_to_operand(value, subst);
            apply_subst_to_operand(context, subst);
        }
        // `future` is the awaited operand (a `Place::Local`); it must be
        // substituted like any other read so a propagated copy-of-param
        // (`_tmp = copy param; await _tmp`) doesn't leave the await pointing at
        // a local whose defining copy was just dead-eliminated. `destination`
        // is a write target and is intentionally left untouched.
        Terminator::Await { future, .. } => {
            apply_subst_to_place_locals(future, subst);
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

/// Whether a value of `RuntimeTy` is guaranteed not to be (or transitively
/// hold) an instance of a class implementing `baml.Cleanup`, purely from its
/// type structure without needing linked class tables.
fn runtime_ty_cannot_contain_cleanup<T: Clone>(ty: &baml_type::RuntimeTy<T>) -> bool {
    use baml_type::RuntimeTy;
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Uint8Array
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..)
        | RuntimeTy::Type
        | RuntimeTy::Resource
        | RuntimeTy::PromptAst
        | RuntimeTy::Never => true,
        RuntimeTy::Future(val, err) => {
            runtime_ty_cannot_contain_cleanup(val) && runtime_ty_cannot_contain_cleanup(err)
        }
        RuntimeTy::List(elem) => runtime_ty_cannot_contain_cleanup(elem),
        RuntimeTy::Map { key, value } => {
            runtime_ty_cannot_contain_cleanup(key) && runtime_ty_cannot_contain_cleanup(value)
        }
        RuntimeTy::Tuple(elems) | RuntimeTy::Union(elems) => {
            elems.iter().all(runtime_ty_cannot_contain_cleanup)
        }
        RuntimeTy::Class(..)
        | RuntimeTy::Interface(..)
        | RuntimeTy::Function { .. }
        | RuntimeTy::TypeAlias(_)
        | RuntimeTy::TypeVar(_)
        | RuntimeTy::AssociatedTypeProjection { .. }
        | RuntimeTy::Unknown => false,
    }
}

/// Simplify `IntrinsicOp::KeepAlive` barriers so they do not pin dead copies,
/// constants, non-cleanup primitives, or inlined closures (and their captured
/// cells):
/// - Drop `KeepAlive` on constants and definitely-non-cleanup types.
/// - Forward `KeepAlive` through single-def copy/widen aliases to immutable
///   sources.
/// - Forward `KeepAlive` on a single-def `MakeClosure` onto its captured
///   locals/cells (when no `FreshCell` can reallocate those cells afterwards),
///   so dead closures can be eliminated and their cells unboxed while still
///   keeping any captured `Cleanup` values rooted.
/// - Deduplicate identical `KeepAlive` places within the same block.
fn simplify_keep_alives(body: &mut MirFunctionBody, arity: usize) {
    #[derive(Clone)]
    enum KeepAliveDef {
        Const,
        Alias(Local),
        Closure(Vec<Place>),
    }

    let has_keep_alive = body.blocks.iter().any(|b| {
        b.statements.iter().any(|s| {
            matches!(
                s.kind,
                crate::StatementKind::Intrinsic {
                    op: crate::IntrinsicOp::KeepAlive,
                    ..
                }
            )
        })
    });
    if !has_keep_alive {
        return;
    }

    let n = body.locals.len();
    let defs = count_local_defs(body);
    let is_immutable_local = |l: Local| {
        !body.locals[l.0].is_captured
            && if l.0 == 0 {
                false
            } else if l.0 <= arity {
                defs[l.0] == 0
            } else {
                defs[l.0] == 1
            }
    };

    let mut fresh_cells: Vec<Vec<(BlockId, usize)>> = vec![Vec::new(); n];
    let mut entry_deref_written = vec![false; n];
    for block in &body.blocks {
        for (idx, stmt) in block.statements.iter().enumerate() {
            match &stmt.kind {
                crate::StatementKind::FreshCell { local, .. } => {
                    fresh_cells[local.0].push((block.id, idx));
                }
                crate::StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(local)),
                    ..
                } if block.id == body.entry => {
                    entry_deref_written[local.0] = true;
                }
                _ => {}
            }
        }
    }

    let reachable_after = |start: BlockId| -> HashSet<BlockId> {
        let mut seen = HashSet::new();
        let mut queue = VecDeque::new();
        if let Some(term) = &body.blocks[start.0].terminator {
            for succ in term.successors() {
                if seen.insert(succ) {
                    queue.push_back(succ);
                }
            }
        }
        if let Some(unwind) = body.blocks[start.0].unwind
            && seen.insert(unwind)
        {
            queue.push_back(unwind);
        }
        while let Some(bid) = queue.pop_front() {
            let blk = &body.blocks[bid.0];
            if let Some(term) = &blk.terminator {
                for succ in term.successors() {
                    if seen.insert(succ) {
                        queue.push_back(succ);
                    }
                }
            }
            if let Some(unwind) = blk.unwind
                && seen.insert(unwind)
            {
                queue.push_back(unwind);
            }
        }
        seen
    };

    let mut single_def: Vec<Option<KeepAliveDef>> = vec![None; n];
    for block in &body.blocks {
        let mut block_deref_written = HashSet::new();
        let mut succ_reachable: Option<HashSet<BlockId>> = None;
        for (idx, stmt) in block.statements.iter().enumerate() {
            match &stmt.kind {
                crate::StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(local)),
                    ..
                } => {
                    block_deref_written.insert(*local);
                }
                crate::StatementKind::Assign {
                    destination: Place::Local(dest),
                    value,
                } if dest.0 > arity && defs[dest.0] == 1 && !body.locals[dest.0].is_captured => {
                    match value {
                        crate::Rvalue::Use(Operand::Constant(_))
                        | crate::Rvalue::Widen(Operand::Constant(_)) => {
                            single_def[dest.0] = Some(KeepAliveDef::Const);
                        }
                        crate::Rvalue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | crate::Rvalue::Widen(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        ) if *src != *dest && is_immutable_local(*src) => {
                            single_def[dest.0] = Some(KeepAliveDef::Alias(*src));
                        }
                        crate::Rvalue::MakeClosure { captures, .. } => {
                            let mut cap_places = Vec::with_capacity(captures.len());
                            let mut all_safe = true;
                            for cap in captures {
                                let (Operand::Copy(Place::Local(c))
                                | Operand::Move(Place::Local(c))) = cap
                                else {
                                    all_safe = false;
                                    break;
                                };
                                if *c == *dest {
                                    all_safe = false;
                                    break;
                                }
                                if body.locals[c.0].is_captured {
                                    let initialized = c.0 <= arity
                                        || block_deref_written.contains(c)
                                        || (block.id != body.entry && entry_deref_written[c.0]);
                                    if !initialized {
                                        all_safe = false;
                                        break;
                                    }
                                    let reach = succ_reachable
                                        .get_or_insert_with(|| reachable_after(block.id));
                                    let reallocated =
                                        fresh_cells[c.0].iter().any(|&(fc_blk, fc_idx)| {
                                            (fc_blk == block.id && fc_idx > idx)
                                                || reach.contains(&fc_blk)
                                        });
                                    if reallocated {
                                        all_safe = false;
                                        break;
                                    }
                                    cap_places.push(Place::Deref(CellId::Local(*c)));
                                } else if is_immutable_local(*c) {
                                    cap_places.push(Place::Local(*c));
                                } else {
                                    all_safe = false;
                                    break;
                                }
                            }
                            if all_safe {
                                single_def[dest.0] = Some(KeepAliveDef::Closure(cap_places));
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    let place_local = |p: &Place| -> Option<Local> {
        match p {
            Place::Local(l) => Some(*l),
            Place::Deref(CellId::Local(l)) => Some(*l),
            _ => None,
        }
    };

    for block in &mut body.blocks {
        let mut seen_places: HashSet<Place> = HashSet::new();
        let mut new_stmts = Vec::with_capacity(block.statements.len());
        for stmt in std::mem::take(&mut block.statements) {
            let crate::StatementKind::Intrinsic {
                op: crate::IntrinsicOp::KeepAlive,
                ref args,
            } = stmt.kind
            else {
                if !matches!(stmt.kind, crate::StatementKind::Nop) {
                    // Never deduplicate a later KeepAlive across an intervening
                    // statement (e.g. an allocation, call, or store).
                    seen_places.clear();
                }
                new_stmts.push(stmt);
                continue;
            };
            let span = stmt.span;
            match args.as_slice() {
                [Operand::Constant(_)] => {}
                [Operand::Copy(Place::Local(start)) | Operand::Move(Place::Local(start))] => {
                    let mut cur = *start;
                    let mut hops = 0;
                    let mut dropped = false;
                    let mut expanded: Option<&[Place]> = None;
                    while hops < n {
                        hops += 1;
                        match &single_def[cur.0] {
                            Some(KeepAliveDef::Const) => {
                                dropped = true;
                                break;
                            }
                            Some(KeepAliveDef::Alias(next)) => {
                                cur = *next;
                            }
                            Some(KeepAliveDef::Closure(places)) => {
                                expanded = Some(places.as_slice());
                                break;
                            }
                            None => break,
                        }
                    }
                    if dropped {
                        continue;
                    }
                    if let Some(places) = expanded {
                        for place in places {
                            if place_local(place).is_some_and(|l| {
                                runtime_ty_cannot_contain_cleanup(&body.locals[l.0].ty)
                            }) {
                                continue;
                            }
                            if seen_places.insert(place.clone()) {
                                new_stmts.push(crate::Statement {
                                    kind: crate::StatementKind::Intrinsic {
                                        op: crate::IntrinsicOp::KeepAlive,
                                        args: vec![Operand::Copy(place.clone())],
                                    },
                                    span,
                                });
                            }
                        }
                    } else if !runtime_ty_cannot_contain_cleanup(&body.locals[cur.0].ty) {
                        let place = Place::Local(cur);
                        if seen_places.insert(place.clone()) {
                            new_stmts.push(crate::Statement {
                                kind: crate::StatementKind::Intrinsic {
                                    op: crate::IntrinsicOp::KeepAlive,
                                    args: vec![Operand::Copy(place)],
                                },
                                span,
                            });
                        }
                    }
                }
                [Operand::Copy(place) | Operand::Move(place)] => {
                    if place_local(place)
                        .is_some_and(|l| runtime_ty_cannot_contain_cleanup(&body.locals[l.0].ty))
                    {
                        continue;
                    }
                    if seen_places.insert(place.clone()) {
                        new_stmts.push(stmt);
                    }
                }
                _ => new_stmts.push(stmt),
            }
        }
        block.statements = new_stmts;
    }
}

// ============================================================================
// Phase 2b: Dead local elimination with renumbering
// ============================================================================

/// Phase 2b: Remove dead locals and renumber densely.
fn eliminate_dead_locals(body: &mut MirFunctionBody, arity: usize) {
    let effects = effects::Analysis::new(body);
    let mut uses = count_local_uses(body);

    for block in &mut body.blocks {
        let mut statements = Vec::with_capacity(block.statements.len());
        for (index, statement) in std::mem::take(&mut block.statements)
            .into_iter()
            .enumerate()
        {
            let discard = match &statement.kind {
                crate::StatementKind::Assign {
                    destination: Place::Local(local),
                    ..
                } if local.0 > arity
                    && uses[local.0] == 0
                    && !effects.discardable[block.id.0][index] =>
                {
                    Some(*local)
                }
                _ => None,
            };
            let span = statement.span;
            statements.push(statement);
            if let Some(local) = discard {
                // Reuse the existing eval-and-drop representation. This read
                // keeps the definition alive and pins evaluation to this point.
                statements.push(crate::Statement {
                    kind: crate::StatementKind::Drop(Place::Local(local)),
                    span,
                });
                uses[local.0] += 1;
            }
        }
        block.statements = statements;
    }

    // Force-alive: terminator destination locals can't be removed because
    // the terminator has side effects (Call, Await, Spawn).
    // Even if the destination local has 0 read-uses, we must keep it.
    for block in &body.blocks {
        if let Some(term) = &block.terminator {
            let dest_local = match term {
                Terminator::Call { destination, .. }
                | Terminator::CallValue { destination, .. } => destination.base_local(),
                Terminator::VirtualCall { destination, .. } => destination.base_local(),
                Terminator::Await { destination, .. } => destination.base_local(),
                Terminator::HeapCall { destination, .. } => destination.base_local(),
                Terminator::Spawn { future, .. } => future.base_local(),
                Terminator::NarrowBind { destination, .. } => Some(*destination),
                _ => None,
            };
            if let Some(l) = dest_local {
                uses[l.0] = uses[l.0].max(1); // ensure it survives
            }
        }
    }

    // Determine which locals to keep: _0 (return) + params + any with uses > 0
    let mut old_to_new: Vec<Option<Local>> = vec![None; body.locals.len()];
    let mut new_locals: Vec<crate::LocalDecl> = Vec::new();

    for (i, local_decl) in body.locals.iter().enumerate() {
        let keep = i == 0 || i <= arity || uses[i] > 0;
        if keep {
            let new_id = Local(new_locals.len());
            old_to_new[i] = Some(new_id);
            new_locals.push(local_decl.clone());
        }
    }

    // If nothing was removed, skip rewriting
    if new_locals.len() == body.locals.len() {
        return;
    }

    // Potentially failing evaluations gained a Drop use above. The remaining
    // dead assignments can be removed without losing effects.
    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            if let crate::StatementKind::Assign {
                destination: Place::Local(l),
                ..
            } = &stmt.kind
            {
                old_to_new[l.0].is_some() // keep only if local survived
            } else {
                true
            }
        });
    }

    // Rewrite all Local references
    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            rewrite_locals_in_statement(stmt, &old_to_new);
        }
        if let Some(term) = &mut block.terminator {
            rewrite_locals_in_terminator(term, &old_to_new);
        }
    }

    // Rewrite the handler landings' error + context locals: the VM writes
    // both, so both are always live (see `count_local_uses`), and a stale one
    // would make the emitter compute a stale slot — see BEP-042
    // baml.errors.Context nested-catch bug.
    for block in &mut body.blocks {
        if let Some(landing) = &mut block.landing {
            for local in [&mut landing.error_local, &mut landing.context_local] {
                *local = old_to_new[local.0]
                    .unwrap_or_else(|| unreachable!("a landing local is always live"));
            }
        }
    }

    body.locals = new_locals;
}

fn remap_local(l: &mut Local, map: &[Option<Local>]) {
    *l = map[l.0].expect("local must have been kept");
}

fn remap_place(p: &mut Place, map: &[Option<Local>]) {
    match p {
        Place::Local(l) => remap_local(l, map),
        Place::Capture(_) => {
            // Capture indices index into the closure's captures array — no local to remap.
        }
        Place::Deref(cell) => {
            if let CellId::Local(local) = cell {
                remap_local(local, map);
            }
        }
        Place::Field { base, .. } => remap_place(base, map),
        Place::Index { base, index, .. } => {
            remap_local(index, map);
            remap_place(base, map);
        }
    }
}

fn remap_operand(op: &mut Operand, map: &[Option<Local>]) {
    match op {
        Operand::Copy(p) | Operand::Move(p) => remap_place(p, map),
        Operand::Constant(_) => {}
    }
}

fn remap_rvalue(rv: &mut crate::Rvalue, map: &[Option<Local>]) {
    match rv {
        crate::Rvalue::Use(op) | crate::Rvalue::Narrow(op) | crate::Rvalue::Widen(op) => {
            remap_operand(op, map);
        }
        crate::Rvalue::BinaryOp { left, right, .. } => {
            remap_operand(left, map);
            remap_operand(right, map);
        }
        crate::Rvalue::UnaryOp { operand, .. } | crate::Rvalue::Convert { operand, .. } => {
            remap_operand(operand, map);
        }
        crate::Rvalue::Uint8Array(_) => {}
        crate::Rvalue::Array(_, elems) | crate::Rvalue::ConcatStrings(elems) => {
            for e in elems {
                remap_operand(e, map);
            }
        }
        crate::Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                remap_operand(k, map);
                remap_operand(v, map);
            }
        }
        crate::Rvalue::Aggregate { fields, .. } => {
            for f in fields {
                remap_operand(f, map);
            }
        }
        crate::Rvalue::Discriminant(p)
        | crate::Rvalue::TypeTag(p)
        | crate::Rvalue::Len(p)
        | crate::Rvalue::IsOmitted(p)
        | crate::Rvalue::Take(p) => {
            remap_place(p, map);
        }
        crate::Rvalue::IsType { operand, .. }
        | crate::Rvalue::IsTypeTag { operand, .. }
        | crate::Rvalue::SatisfiesBound { ty: operand, .. } => {
            remap_operand(operand, map);
        }
        crate::Rvalue::MakeClosure { captures, .. } => {
            for cap in captures {
                remap_operand(cap, map);
            }
        }
        crate::Rvalue::MakeVirtualFunction { type_args, .. } => {
            for arg in type_args {
                remap_operand(arg, map);
            }
        }
        crate::Rvalue::Heap { args, .. } => {
            for arg in args {
                remap_operand(arg, map);
            }
        }
        crate::Rvalue::MakeBoundMethod { receiver, .. }
        | crate::Rvalue::MakeVirtualBoundMethod { receiver, .. }
        | crate::Rvalue::VirtualFieldAccess { receiver, .. } => {
            remap_operand(receiver, map);
        }
        crate::Rvalue::MakeGenericFunctionFromValue { value, .. } => {
            remap_operand(value, map);
        }
        crate::Rvalue::LoadType { .. }
        | crate::Rvalue::TraceHookSettings { .. }
        | crate::Rvalue::Site(_)
        | crate::Rvalue::PackageConst(_)
        | crate::Rvalue::MakeGenericFunction { .. } => {
            // No local operands — nothing to remap.
        }
    }
}

pub(crate) fn rewrite_locals_in_statement(stmt: &mut crate::Statement, map: &[Option<Local>]) {
    match &mut stmt.kind {
        crate::StatementKind::Assign { destination, value } => {
            remap_place(destination, map);
            remap_rvalue(value, map);
        }
        crate::StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            remap_operand(receiver, map);
            remap_operand(value, map);
        }
        crate::StatementKind::StoreGlobal { value, .. } => remap_operand(value, map),
        crate::StatementKind::Drop(p) => remap_place(p, map),
        crate::StatementKind::FreshCell { local, .. } => remap_local(local, map),
        crate::StatementKind::Nop => {}
        crate::StatementKind::Intrinsic { args, .. } => {
            for arg in args {
                remap_operand(arg, map);
            }
        }
    }
}

pub(crate) fn rewrite_locals_in_terminator(term: &mut Terminator, map: &[Option<Local>]) {
    match term {
        Terminator::Branch { condition, .. } => remap_operand(condition, map),
        Terminator::NarrowBind {
            source,
            destination,
            ..
        } => {
            remap_operand(source, map);
            remap_local(destination, map);
        }
        Terminator::Switch { discriminant, .. } => remap_operand(discriminant, map),
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => {
            remap_operand(callee, map);
            for arg in args {
                remap_operand(arg, map);
            }

            remap_place(destination, map);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            // No callee operand — the method is resolved at runtime from `iface`.
            for arg in args {
                remap_operand(arg, map);
            }

            remap_place(destination, map);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for ta in type_args {
                remap_operand(ta, map);
            }
            for arg in args {
                remap_operand(arg, map);
            }
            remap_place(destination, map);
        }
        Terminator::Spawn { plan, future, .. } => {
            remap_operand(plan, map);
            remap_place(future, map);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            remap_place(future, map);
            remap_place(destination, map);
        }
        Terminator::Throw { value } => {
            remap_operand(value, map);
        }
        Terminator::Rethrow { value, context } => {
            remap_operand(value, map);
            remap_operand(context, map);
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

/// Call `f` on every place a statement reads or writes, whole: a projection
/// is visited once, as the place it is. The mutable sibling of the local
/// rewriting above, for a rewrite that is not a renumbering.
pub(crate) fn for_each_place_in_statement(
    stmt: &mut crate::Statement,
    f: &mut impl FnMut(&mut Place),
) {
    let operand = |op: &mut Operand, f: &mut dyn FnMut(&mut Place)| {
        if let Operand::Copy(place) | Operand::Move(place) = op {
            f(place);
        }
    };
    match &mut stmt.kind {
        crate::StatementKind::Assign { destination, value } => {
            f(destination);
            match value {
                crate::Rvalue::Use(op)
                | crate::Rvalue::Narrow(op)
                | crate::Rvalue::Widen(op)
                | crate::Rvalue::UnaryOp { operand: op, .. }
                | crate::Rvalue::Convert { operand: op, .. }
                | crate::Rvalue::IsType { operand: op, .. }
                | crate::Rvalue::IsTypeTag { operand: op, .. }
                | crate::Rvalue::SatisfiesBound { ty: op, .. }
                | crate::Rvalue::MakeBoundMethod { receiver: op, .. }
                | crate::Rvalue::MakeVirtualBoundMethod { receiver: op, .. }
                | crate::Rvalue::VirtualFieldAccess { receiver: op, .. }
                | crate::Rvalue::MakeGenericFunctionFromValue { value: op, .. } => operand(op, f),
                crate::Rvalue::BinaryOp { left, right, .. } => {
                    operand(left, f);
                    operand(right, f);
                }
                crate::Rvalue::Array(_, operands)
                | crate::Rvalue::ConcatStrings(operands)
                | crate::Rvalue::Aggregate {
                    fields: operands, ..
                }
                | crate::Rvalue::MakeClosure {
                    captures: operands, ..
                }
                | crate::Rvalue::MakeVirtualFunction {
                    type_args: operands,
                    ..
                } => {
                    for op in operands {
                        operand(op, f);
                    }
                }
                crate::Rvalue::Map(_, _, entries) => {
                    for (key, value) in entries {
                        operand(key, f);
                        operand(value, f);
                    }
                }
                crate::Rvalue::Heap { args, .. } => {
                    for arg in args {
                        operand(arg, f);
                    }
                }
                crate::Rvalue::Discriminant(place)
                | crate::Rvalue::TypeTag(place)
                | crate::Rvalue::Len(place)
                | crate::Rvalue::IsOmitted(place)
                | crate::Rvalue::Take(place) => f(place),
                crate::Rvalue::Uint8Array(_)
                | crate::Rvalue::LoadType { .. }
                | crate::Rvalue::TraceHookSettings { .. }
                | crate::Rvalue::Site(_)
                | crate::Rvalue::PackageConst(_)
                | crate::Rvalue::MakeGenericFunction { .. } => {}
            }
        }
        crate::StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            operand(receiver, f);
            operand(value, f);
        }
        crate::StatementKind::StoreGlobal { value, .. } => operand(value, f),
        crate::StatementKind::Drop(place) => f(place),
        crate::StatementKind::Intrinsic { args, .. } => {
            for arg in args {
                operand(arg, f);
            }
        }
        crate::StatementKind::FreshCell { .. } | crate::StatementKind::Nop => {}
    }
}

/// [`for_each_place_in_statement`] for a terminator.
pub(crate) fn for_each_place_in_terminator(term: &mut Terminator, f: &mut impl FnMut(&mut Place)) {
    let operand = |op: &mut Operand, f: &mut dyn FnMut(&mut Place)| {
        if let Operand::Copy(place) | Operand::Move(place) = op {
            f(place);
        }
    };
    match term {
        Terminator::Branch { condition: op, .. }
        | Terminator::Switch {
            discriminant: op, ..
        }
        | Terminator::NarrowBind { source: op, .. }
        | Terminator::Throw { value: op } => operand(op, f),
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => {
            operand(callee, f);
            for arg in args {
                operand(arg, f);
            }
            f(destination);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            for arg in args {
                operand(arg, f);
            }
            f(destination);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for ta in type_args {
                operand(ta, f);
            }
            for arg in args {
                operand(arg, f);
            }
            f(destination);
        }
        Terminator::Spawn { plan, future, .. } => {
            operand(plan, f);
            f(future);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            f(future);
            f(destination);
        }
        Terminator::Rethrow { value, context } => {
            operand(value, f);
            operand(context, f);
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

// ============================================================================
// Phase 4: Post-optimization MIR validation
// ============================================================================

/// Verify MIR structural invariants after optimization.
///
/// Run through [`verify`]. Catches invariant drift between
/// lowering, optimization, and downstream consumers. Modeled after V1's
/// `verifier.rs`. `generics` is the enclosing function's generic frame, and
/// `checked_self` the type checker's type for its `self` parameter, if any.
/// `name` is rendered only inside a failing assertion.
fn verify_mir<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[crate::InlineScope],
    arity: usize,
    generics: &[baml_type::ParamTy],
    checked_self: Option<&baml_type::Ty>,
    name: &dyn fmt::Display,
) {
    let db = lookup.db();
    let num_blocks = body.blocks.len();
    let num_locals = body.locals.len();

    // 1. Block ID / index density: block.id must equal its position.
    //    (Same as V1 verifier.rs:20-28)
    for (idx, block) in body.blocks.iter().enumerate() {
        assert!(
            block.id == BlockId(idx),
            "block id/index mismatch in {}: block.id={:?}, index=bb{}",
            name,
            block.id,
            idx,
        );
    }

    // 2. Every block must be terminated.
    for block in &body.blocks {
        assert!(
            block.terminator.is_some(),
            "unterminated block {:?} in MIR function {}",
            block.id,
            name,
        );
    }

    // 3. All BlockId references in terminators must be in-range.
    for block in &body.blocks {
        if let Some(term) = &block.terminator {
            for succ in term.successors() {
                assert!(
                    succ.0 < num_blocks,
                    "dangling BlockId {:?} in terminator of {:?} in MIR function {}",
                    succ,
                    block.id,
                    name,
                );
            }
        }
    }

    // 4. All Local references must be in-range.
    //    Walk every Place/Operand in statements and terminators.
    let check_local = |l: Local, ctx: &str| {
        assert!(
            l.0 < num_locals,
            "dangling Local {l} in {ctx} of MIR function {name}",
        );
    };

    let check_place = |p: &Place, ctx: &str| {
        let mut cur = p;
        loop {
            match cur {
                Place::Local(l) => {
                    check_local(*l, ctx);
                    break;
                }
                Place::Capture(_) => {
                    // Capture index — no local to check.
                    break;
                }
                Place::Deref(cell) => {
                    // The value in a cell: a local's cell is a captured local's.
                    if let CellId::Local(l) = cell {
                        check_local(*l, ctx);
                        assert!(
                            body.local(*l).is_captured,
                            "deref of uncaptured {l} in {ctx} of MIR function {name}",
                        );
                    }
                    break;
                }
                Place::Field { base, field } => {
                    verify_projection(lookup, body, base, *field, ctx, name);
                    cur = base;
                }
                Place::Index { base, index, .. } => {
                    check_local(*index, ctx);
                    cur = base;
                }
            }
        }
    };

    let check_operand = |op: &Operand, ctx: &str| match op {
        Operand::Copy(p) | Operand::Move(p) => check_place(p, ctx),
        Operand::Constant(_) => {}
    };

    for block in &body.blocks {
        let blk = format!("{:?}", block.id);
        for stmt in &block.statements {
            match &stmt.kind {
                crate::StatementKind::Assign { destination, value } => {
                    check_place(destination, &blk);
                    match value {
                        crate::Rvalue::Use(op)
                        | crate::Rvalue::Narrow(op)
                        | crate::Rvalue::Widen(op) => check_operand(op, &blk),
                        crate::Rvalue::BinaryOp { left, right, .. } => {
                            check_operand(left, &blk);
                            check_operand(right, &blk);
                        }
                        crate::Rvalue::UnaryOp { operand, .. }
                        | crate::Rvalue::Convert { operand, .. } => check_operand(operand, &blk),
                        crate::Rvalue::Uint8Array(_) => {}
                        crate::Rvalue::Array(_, elems) | crate::Rvalue::ConcatStrings(elems) => {
                            for e in elems {
                                check_operand(e, &blk);
                            }
                        }
                        crate::Rvalue::Map(_, _, entries) => {
                            for (k, v) in entries {
                                check_operand(k, &blk);
                                check_operand(v, &blk);
                            }
                        }
                        crate::Rvalue::Aggregate { fields, .. } => {
                            for f in fields {
                                check_operand(f, &blk);
                            }
                        }
                        crate::Rvalue::Discriminant(p)
                        | crate::Rvalue::TypeTag(p)
                        | crate::Rvalue::Len(p)
                        | crate::Rvalue::IsOmitted(p)
                        | crate::Rvalue::Take(p) => check_place(p, &blk),
                        crate::Rvalue::IsType { operand, .. }
                        | crate::Rvalue::IsTypeTag { operand, .. }
                        | crate::Rvalue::SatisfiesBound { ty: operand, .. } => {
                            check_operand(operand, &blk);
                        }
                        crate::Rvalue::MakeClosure { captures, .. } => {
                            for cap in captures {
                                check_operand(cap, &blk);
                            }
                        }
                        crate::Rvalue::MakeVirtualFunction { type_args, .. } => {
                            for arg in type_args {
                                check_operand(arg, &blk);
                            }
                        }
                        crate::Rvalue::Heap { args, .. } => {
                            for arg in args {
                                check_operand(arg, &blk);
                            }
                        }
                        crate::Rvalue::MakeBoundMethod { receiver, .. }
                        | crate::Rvalue::MakeVirtualBoundMethod { receiver, .. }
                        | crate::Rvalue::VirtualFieldAccess { receiver, .. } => {
                            check_operand(receiver, &blk);
                        }
                        crate::Rvalue::MakeGenericFunctionFromValue { value, .. } => {
                            check_operand(value, &blk);
                        }
                        crate::Rvalue::LoadType { .. }
                        | crate::Rvalue::TraceHookSettings { .. }
                        | crate::Rvalue::Site(_)
                        | crate::Rvalue::PackageConst(_)
                        | crate::Rvalue::MakeGenericFunction { .. } => {
                            // LoadType takes no local operands — nothing to check.
                        }
                    }
                }
                crate::StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    check_operand(receiver, &blk);
                    check_operand(value, &blk);
                }
                crate::StatementKind::StoreGlobal { value, .. } => check_operand(value, &blk),
                crate::StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        check_operand(arg, &blk);
                    }
                }
                crate::StatementKind::Drop(p) => check_place(p, &blk),
                crate::StatementKind::FreshCell { local, .. } => check_local(*local, &blk),
                // Exhaustive rather than wildcarded: an operand-carrying
                // statement kind that skips this check loses the one cheap
                // tripwire for a reference to a retired local.
                crate::StatementKind::Nop => {}
            }
        }
    }

    // 4b. Also check Local references in terminators.
    for block in &body.blocks {
        let blk = format!("{:?}", block.id);
        if let Some(term) = &block.terminator {
            match term {
                Terminator::Branch { condition, .. } => check_operand(condition, &blk),
                Terminator::NarrowBind {
                    source,
                    destination,
                    ..
                } => {
                    check_operand(source, &blk);
                    check_local(*destination, &blk);
                }
                Terminator::Switch { discriminant, .. } => check_operand(discriminant, &blk),
                Terminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                }
                | Terminator::CallValue {
                    callee,
                    args,
                    destination,
                    ..
                } => {
                    check_operand(callee, &blk);
                    for a in args {
                        check_operand(a, &blk);
                    }

                    check_place(destination, &blk);
                }
                Terminator::VirtualCall {
                    args, destination, ..
                } => {
                    // No callee operand — the method is resolved at runtime from `iface`.
                    for a in args {
                        check_operand(a, &blk);
                    }

                    check_place(destination, &blk);
                }
                Terminator::HeapCall {
                    type_args,
                    args,
                    destination,
                    ..
                } => {
                    for ta in type_args {
                        check_operand(ta, &blk);
                    }
                    for a in args {
                        check_operand(a, &blk);
                    }
                    check_place(destination, &blk);
                }
                Terminator::Spawn { plan, future, .. } => {
                    check_operand(plan, &blk);
                    check_place(future, &blk);
                }
                Terminator::Await {
                    future,
                    destination,
                    ..
                } => {
                    check_place(future, &blk);
                    check_place(destination, &blk);
                }
                Terminator::Throw { value } => {
                    check_operand(value, &blk);
                }
                Terminator::Rethrow { value, context } => {
                    check_operand(value, &blk);
                    check_operand(context, &blk);
                }
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            }
        }
    }

    // 5. Exhaustive switches must have Unreachable otherwise block.
    //    (Same as V1 verifier.rs:72-88)
    for block in &body.blocks {
        if let Some(Terminator::Switch {
            otherwise,
            exhaustive,
            ..
        }) = &block.terminator
        {
            if *exhaustive {
                let otherwise_block = &body.blocks[otherwise.0];
                let is_unreachable = otherwise_block.statements.is_empty()
                    && matches!(otherwise_block.terminator, Some(Terminator::Unreachable));
                assert!(
                    is_unreachable,
                    "exhaustive switch in {:?} has non-unreachable default block {:?} in MIR function {}",
                    block.id, otherwise, name,
                );
            }
        }
    }

    // 7. Handler edges point at handler blocks, and landings name valid locals.
    for block in &body.blocks {
        for (edge, target) in [("unwind", block.unwind), ("handling", block.handling)] {
            let Some(target) = target else {
                continue;
            };
            assert!(
                target.0 < num_blocks,
                "dangling {edge} {target:?} of {:?} in MIR function {name}",
                block.id,
            );
            assert!(
                body.blocks[target.0].landing.is_some(),
                "{edge} {target:?} of {:?} is not a handler block in MIR function {name}",
                block.id,
            );
        }
        if let Some(landing) = block.landing {
            for local in [landing.error_local, landing.context_local] {
                assert!(
                    local.0 < num_locals,
                    "dangling landing local {local} of handler {:?} in MIR function {name}",
                    block.id,
                );
            }
        }
    }

    // 9. Entry block must be valid.
    assert!(
        body.entry.0 < num_blocks,
        "entry block {:?} out of range in MIR function {}",
        body.entry,
        name,
    );

    // 10. Every read is definitely assigned; every captured access has its cell.
    verify_definite_assignment(lookup, body, inline_scopes, arity, name);

    // 11. The CFG is reducible: every loop is entered only at its header.
    //     Lowering only builds such loops; this checks the passes kept it so.
    if let Err(blocks) = crate::reducible::check(body) {
        panic!(
            "irreducible control flow in MIR function {name}: a cycle with more than one entry \
             among {blocks:?}",
        );
    }

    // 12. Every local's declared type is spelled in this function's terms,
    //     and none says `null` of a local that holds something else.
    verify_local_types(body, generics, name, &|callee| {
        let Operand::Constant(
            crate::Constant::Function(func_id)
            | crate::Constant::GenericFunction { func: func_id, .. },
        ) = callee
        else {
            return false;
        };
        let Some(function) = lookup.resolve_function_ref(*func_id) else {
            return false;
        };
        let declared = baml_compiler2_hir_ty::facts::expand_generic_aliases(
            db,
            &baml_compiler2_hir_ty::callable::callable_signature(db, function).return_type,
        );
        DeclRuntimeTy::try_from(&declared).is_ok_and(|declared| excludes_null(&declared))
    });

    // 13. No local is typed as a builtin's carrier class.
    let viewpoint = baml_compiler2_hir_ty::render::Viewpoint::canonical(db);
    verify_no_carrier_classes(
        body,
        baml_compiler2_hir::package::lang_roots(db),
        &|id| lookup.resolve_type_def(id),
        &|ty| baml_type::Ty::from(&lookup.resolve_runtime_ty(ty)).render_with(&viewpoint),
        name,
    );

    // 14. A `self` parameter is declared `null` only when the checker says
    //     it is (`implements Equals for null`), never as a placeholder.
    if let Some(checked) = checked_self
        && !matches!(checked, baml_type::Ty::Null)
    {
        for (index, local) in body.locals.iter().enumerate().skip(1).take(arity) {
            assert!(
                !(local
                    .name
                    .as_ref()
                    .is_some_and(|name| name.as_str() == "self")
                    && matches!(local.ty, crate::RuntimeTy::Null)),
                "{} is the `self` parameter of MIR function {name}, of type `{}`, and is \
                 declared `null`",
                Local(index),
                checked.render_with(&viewpoint),
            );
        }
    }

    // 15. A value is copied, and passed to a direct call, only at a type its
    //     declaration allows.
    verify_operand_types(lookup, body, name);

    // 16. No slot of a tuple is written: a tuple is a value, and what a test
    //     shows of one holds for every copy of it.
    for block in &body.blocks {
        let assigned = block.statements.iter().filter_map(|stmt| match &stmt.kind {
            crate::StatementKind::Assign { destination, .. } => Some(destination),
            _ => None,
        });
        let returned = block
            .terminator
            .as_ref()
            .and_then(scalar_replace::terminator_destination);
        for destination in assigned.chain(returned) {
            let is_slot = matches!(destination, Place::Field { base, .. } if matches!(
                crate::dispatch::place_ty(lookup, body.declared(), base),
                Some(crate::DeclRuntimeTy::Tuple(_))
            ));
            assert!(
                !is_slot,
                "a tuple's slot is written at {destination} in MIR function {name}"
            );
        }
    }
}

/// No local's declared type, at any depth, is a class the compiler alias
/// table says IS a builtin type (`baml.Float` is `float`, `baml.Array<T>` is
/// `T[]`). The carrier class only anchors the builtin's methods; a value is
/// never of it. A user's own `class Array<T>` is nominal and passes.
/// `render` spells a type in the failure message.
fn verify_no_carrier_classes(
    body: &MirFunctionBody,
    lang: baml_base::LangRoots,
    resolve_head: &dyn Fn(crate::TypeDefId) -> Option<baml_type::DeclName>,
    render: &dyn Fn(&crate::RuntimeTy) -> String,
    name: &dyn fmt::Display,
) {
    fn find_carrier(
        ty: &crate::RuntimeTy,
        lang: baml_base::LangRoots,
        resolve_head: &dyn Fn(crate::TypeDefId) -> Option<baml_type::DeclName>,
    ) -> Option<&'static baml_type::compiler_aliases::CompilerAlias> {
        if let crate::RuntimeTy::Class(class, args) = ty
            && let Some(decl) = resolve_head(*class)
            && let Some(alias) = baml_type::compiler_aliases::by_definition(lang, &decl)
            && alias.class_carrier(args.len()).is_some()
        {
            return Some(alias);
        }
        let mut found = None;
        ty.visit_children(&mut |child| {
            if found.is_none() {
                found = find_carrier(child, lang, resolve_head);
            }
        });
        found
    }
    let violations: Vec<String> = body
        .locals
        .iter()
        .enumerate()
        .filter_map(|(index, local)| {
            find_carrier(&local.ty, lang, resolve_head).map(|alias| {
                format!(
                    "{} is declared `{}`, which names the carrier class of `{}`",
                    Local(index),
                    render(&local.ty),
                    alias.display_name(),
                )
            })
        })
        .collect();
    assert!(
        violations.is_empty(),
        "MIR function {name} types locals as builtin carrier classes:\n  {}",
        violations.join("\n  "),
    );
}

/// A field is projected only from a value declared to have it: a local, or
/// the value in its cell, declared a class or a tuple; or a field its class
/// declares as one, without naming a type parameter of the class. A field
/// declared `T` holds whatever `T` is at the receiver, which no declaration
/// in this function says, so a chain does not project on through it: it
/// copies the field into a local of the type first.
///
/// Fields reached through an index, a capture, or a tuple element are not
/// judged.
fn verify_projection<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    base: &Place,
    field: usize,
    ctx: &str,
    name: &dyn fmt::Display,
) {
    use baml_compiler2_hir_ty::layout;
    let db = lookup.db();

    let base_ty: DeclRuntimeTy = match base {
        Place::Local(local) | Place::Deref(CellId::Local(local)) => {
            lookup.resolve_runtime_ty(&body.locals[local.0].ty)
        }
        Place::Field {
            base: outer,
            field: slot,
        } => {
            let outer_ty = match &**outer {
                Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                    lookup.resolve_runtime_ty(&body.locals[local.0].ty)
                }
                _ => return,
            };
            let baml_type::RuntimeTy::Class(class_head, _) = &outer_ty else {
                return;
            };
            let Some(class) = layout::class_ref_of(db, class_head) else {
                return;
            };
            let Some((field_name, declared)) =
                layout::class_fields(db, class).into_iter().nth(*slot)
            else {
                return;
            };
            let generics = layout::class_generic_params(db, class);
            let through_parameter = baml_type::contains_ty_where(
                &declared,
                &|ty| matches!(ty, baml_type::Ty::TypeVar(param) if generics.contains(param)),
            );
            assert!(
                !through_parameter,
                "{base:?} is the field `{field_name}`, declared through a type parameter, and is \
                 projected in {ctx} of MIR function {name}",
            );
            let aliases = &crate::resolved_aliases_for_package(db, class_head.root()).0;
            match baml_type::lower_to_runtime(&declared, aliases) {
                Ok(ty) => ty,
                Err(_) => return,
            }
        }
        Place::Index { .. } | Place::Capture(_) | Place::Deref(CellId::Capture(_)) => return,
    };
    let mut resolved_base_ty = base_ty.clone();
    let mut seen_aliases = Vec::new();
    while let baml_type::RuntimeTy::TypeAlias(alias) = &resolved_base_ty {
        if seen_aliases.contains(alias) {
            break;
        }
        seen_aliases.push(alias.clone());
        let aliases = &crate::resolved_aliases_for_package(db, alias.root()).0;
        let Some(target) = aliases.aliases.get(alias) else {
            break;
        };
        let Ok(next) = baml_type::lower_to_runtime(target, aliases) else {
            return;
        };
        resolved_base_ty = next;
    }
    let has_field = match &resolved_base_ty {
        baml_type::RuntimeTy::Class(class, _) => layout::class_ref_of(db, class)
            .is_none_or(|class| field < layout::class_field_count(db, class)),
        baml_type::RuntimeTy::Tuple(elements) => field < elements.len(),
        _ => false,
    };
    assert!(
        has_field,
        "field {field} is projected from {base:?}, declared `{base_ty:?}`, in {ctx} of MIR \
         function {name}",
    );
}

/// Whether `ty` is a type a value of any other such type never is: a
/// scalar, or a class with no type arguments. A copy or a call argument
/// between two different ones is a value at a type its declaration rules
/// out.
fn is_exact_type(ty: &DeclRuntimeTy) -> bool {
    use baml_type::RuntimeTy;
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Uint8Array => true,
        RuntimeTy::Class(_, args) => args.is_empty(),
        _ => false,
    }
}

/// Whether a value declared `held` may be used where `wanted` is declared,
/// judged only between [exact types](is_exact_type): `None` when either is
/// not one, or `held` is a literal or `never`, whose values the rule does
/// not look at.
fn exact_type_fits(wanted: &DeclRuntimeTy, held: &DeclRuntimeTy) -> Option<bool> {
    use baml_type::RuntimeTy;
    if matches!(held, RuntimeTy::Literal(..) | RuntimeTy::Never) {
        return None;
    }
    (is_exact_type(wanted) && is_exact_type(held)).then(|| wanted == held)
}

/// A copy between locals, a constant stored in a local, and an argument of
/// a direct call to a function that takes no type arguments each hold a
/// value at a type the destination's declaration allows, as far as
/// [`exact_type_fits`] judges.
///
/// A copy from a union, `unknown`, or a type parameter into one of its
/// members is how MIR narrows (after a type test), and widening is free, so
/// neither is judged; a call whose arguments are laid out by name, or
/// passes optional ones, is not judged either.
///
/// A copy in a block the inliner copied in is not judged: the callee's type
/// parameters are replaced by the call's types, which can make such a
/// narrowing impossible (`let s: string = x` for an `x: T` called at `int`).
/// The type test that guards it then never passes, so the copy never runs.
fn verify_operand_types<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    name: &dyn fmt::Display,
) {
    use baml_type::RuntimeTy;

    use crate::{Constant, Rvalue, StatementKind};
    let db = lookup.db();
    let local_ty = |operand: &Operand| -> Option<DeclRuntimeTy> {
        match operand {
            Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => {
                Some(lookup.resolve_runtime_ty(&body.locals[local.0].ty))
            }
            Operand::Constant(constant) => match constant {
                Constant::Int(_) => Some(RuntimeTy::Int),
                Constant::Float(_) => Some(RuntimeTy::Float),
                Constant::Bool(_) => Some(RuntimeTy::Bool),
                Constant::String(_) => Some(RuntimeTy::String),
                _ => None,
            },
            _ => None,
        }
    };
    for block in &body.blocks {
        for statement in &block.statements {
            if block.inline.is_none()
                && let StatementKind::Assign {
                    destination: Place::Local(destination),
                    value: Rvalue::Use(operand),
                } = &statement.kind
                && let Some(held) = local_ty(operand)
            {
                let dest_ty = lookup.resolve_runtime_ty(&body.locals[destination.0].ty);
                assert!(
                    exact_type_fits(&dest_ty, &held) != Some(false),
                    "{destination}, declared `{dest_ty:?}`, is assigned {operand:?}, a `{held:?}`, in {:?} \
                     of MIR function {name}",
                    block.id,
                );
            }
        }
        let Some(Terminator::Call {
            has_trace,
            callee: Operand::Constant(Constant::Function(func_id)),
            args,
            ntypeargs: 0,
            ..
        }) = &block.terminator
        else {
            continue;
        };
        let Some(function) = lookup.resolve_function_ref(*func_id) else {
            continue;
        };
        let signature = baml_compiler2_hir_ty::callable::callable_signature(db, function);
        let values = &args[..args.len() - usize::from(*has_trace)];
        if !signature.generic_params.is_empty() || values.len() != signature.params.len() {
            continue;
        }
        for (index, (param, argument)) in signature.params.iter().zip(values).enumerate() {
            let expanded = baml_compiler2_hir_ty::facts::expand_generic_aliases(db, &param.ty);
            let Ok(wanted) = DeclRuntimeTy::try_from(&expanded) else {
                continue;
            };
            if let Some(held) = local_ty(argument)
                && exact_type_fits(&wanted, &held) == Some(false)
            {
                panic!(
                    "argument {index} of the call in {:?} of MIR function {name} is \
                     {argument:?}, a `{held:?}`, where the callee declares `{wanted:?}`",
                    block.id,
                );
            }
        }
    }
}

/// Every local's declared type is spelled in the function's own terms, and
/// says `null` only of a local that may hold `null`.
///
/// A type variable in a local's type is one of `generics`, the enclosing
/// function's frame, or a block-scoped `let type` binding. The type
/// parameters of a callee copied in mean nothing here.
///
/// `null` as a declared type has been the placeholder for a type lowering
/// did not look up. So a local declared `null` is never a future that is
/// launched or awaited, never a freshly built aggregate, never the value of
/// a future whose type says it is not `null`, and never the result of a call
/// whose callee `returns_a_value`: one declared to return a type `null` is
/// no value of.
fn verify_local_types(
    body: &MirFunctionBody,
    generics: &[baml_type::ParamTy],
    name: &dyn fmt::Display,
    returns_a_value: &dyn Fn(&Operand) -> bool,
) {
    fn foreign_type_var(
        ty: &crate::RuntimeTy,
        generics: &[baml_type::ParamTy],
    ) -> Option<baml_type::ParamTy> {
        if let crate::RuntimeTy::TypeVar(param) = ty {
            return (!param.is_scoped() && !generics.contains(param)).then(|| param.clone());
        }
        let mut found = None;
        ty.visit_children(&mut |child| {
            if found.is_none() {
                found = foreign_type_var(child, generics);
            }
        });
        found
    }
    for (index, local) in body.locals.iter().enumerate() {
        if let Some(param) = foreign_type_var(&local.ty, generics) {
            panic!(
                "{} is declared with type parameter `{param}`, which MIR function {name} does \
                 not have",
                Local(index),
            );
        }
    }

    let declared_null = |place: &Place| match place {
        Place::Local(local) => matches!(body.locals[local.0].ty, crate::RuntimeTy::Null),
        _ => false,
    };
    for block in &body.blocks {
        for statement in &block.statements {
            if let crate::StatementKind::Assign {
                destination,
                value: crate::Rvalue::Aggregate { .. },
            } = &statement.kind
            {
                assert!(
                    !declared_null(destination),
                    "{destination:?} is declared `null` and holds an aggregate in {:?} of MIR \
                     function {name}",
                    block.id,
                );
            }
        }
        let (what, destination, holds_a_value) = match &block.terminator {
            Some(
                Terminator::Call {
                    callee,
                    destination,
                    ..
                }
                | Terminator::CallValue {
                    callee,
                    destination,
                    ..
                },
            ) => ("a call's result", destination, returns_a_value(callee)),
            Some(Terminator::Spawn { future, .. }) => ("a launched future", future, true),
            Some(Terminator::Await {
                future,
                destination,
                ..
            }) => {
                assert!(
                    !declared_null(future),
                    "{future:?} is declared `null` and awaited in {:?} of MIR function {name}",
                    block.id,
                );
                let value_excludes_null = match future {
                    Place::Local(local) => matches!(
                        &body.locals[local.0].ty,
                        crate::RuntimeTy::Future(value, _) if excludes_null(value)
                    ),
                    _ => false,
                };
                ("an awaited value", destination, value_excludes_null)
            }
            _ => continue,
        };
        assert!(
            !(holds_a_value && declared_null(destination)),
            "{destination:?} is declared `null` and holds {what} in {:?} of MIR function {name}",
            block.id,
        );
    }
}

/// Whether `null` is no value of `ty`, going by its outermost form alone.
fn excludes_null<H: baml_type::Head>(ty: &baml_type::RuntimeTy<H>) -> bool {
    use baml_type::RuntimeTy;
    matches!(
        ty,
        RuntimeTy::Int
            | RuntimeTy::Bigint
            | RuntimeTy::Float
            | RuntimeTy::String
            | RuntimeTy::Bool
            | RuntimeTy::Uint8Array
            | RuntimeTy::Class(..)
            | RuntimeTy::Enum(_)
            | RuntimeTy::EnumVariant(..)
            | RuntimeTy::List(_)
            | RuntimeTy::Map { .. }
            | RuntimeTy::Tuple(_)
            | RuntimeTy::Function { .. }
            | RuntimeTy::Future(..)
    )
}

/// Every read of a local is dominated by a write to it, and every read, write,
/// or closure capture of a captured local is dominated by one of its
/// `FreshCell`s — parameters by frame entry, where the emitter cells them.
///
/// The cell half is what lets the emitter discard an unused deref load and
/// what makes a closure created in a loop see its own iteration's binding:
/// lowering creates a captured binding's cell exactly where the binding is
/// created, and this check is the tripwire for a declaration site that did
/// not.
///
/// A forward dataflow over "definitely assigned" and "definitely celled",
/// meeting by intersection. Roots are the entry block, with the parameters
/// assigned (and celled when captured), and each catch handler, which the
/// runtime enters with the region's error local and stack-trace local
/// written. A trap anywhere in a protected block reaches the handler, so each
/// body block's end-of-statements state flows there too; that over-counts
/// what the handler can rely on only for locals declared inside the protected
/// body, which the handler cannot name.
fn verify_definite_assignment<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[crate::InlineScope],
    arity: usize,
    name: &dyn fmt::Display,
) {
    #[derive(Clone)]
    struct State {
        assigned: Vec<bool>,
        celled: Vec<bool>,
    }

    impl State {
        /// Intersect `other` into `self`; whether anything changed.
        fn meet(&mut self, other: &State) -> bool {
            let mut changed = false;
            for (mine, theirs) in self
                .assigned
                .iter_mut()
                .chain(self.celled.iter_mut())
                .zip(other.assigned.iter().chain(other.celled.iter()))
            {
                if *mine && !*theirs {
                    *mine = false;
                    changed = true;
                }
            }
            changed
        }
    }

    fn join(
        block: BlockId,
        incoming: &State,
        state_in: &mut [Option<State>],
        worklist: &mut VecDeque<BlockId>,
    ) {
        let changed = match &mut state_in[block.0] {
            Some(existing) => existing.meet(incoming),
            slot @ None => {
                *slot = Some(incoming.clone());
                true
            }
        };
        if changed {
            worklist.push_back(block);
        }
    }

    // A failed check prints the body, since the block id alone rarely says
    // which lowering path is wrong.
    macro_rules! check {
        ($cond:expr, $($arg:tt)+) => {
            if !$cond {
                panic!(
                    "{}\n\n{}",
                    format_args!($($arg)+),
                    crate::pretty::display_body(lookup, body, inline_scopes, arity)
                );
            }
        };
    }

    let num_locals = body.locals.len();
    let is_captured = |local: Local| body.local(local).is_captured;

    // What a terminator assigns on each outgoing edge. Handler edges from
    // traps are not terminator edges; they are added from the blocks' `unwind`.
    let edges = |term: &Terminator| -> Vec<(BlockId, Option<Local>)> {
        let local_of = |place: &Place| match place {
            Place::Local(local) => Some(*local),
            Place::Capture(_) | Place::Field { .. } | Place::Index { .. } | Place::Deref(_) => None,
        };
        match term {
            Terminator::Goto { target } => vec![(*target, None)],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![(*then_block, None), (*else_block, None)],
            Terminator::NarrowBind {
                destination,
                then_block,
                else_block,
                ..
            } => vec![(*then_block, Some(*destination)), (*else_block, None)],
            Terminator::Switch {
                arms, otherwise, ..
            } => arms
                .iter()
                .map(|(_, block)| (*block, None))
                .chain(std::iter::once((*otherwise, None)))
                .collect(),
            Terminator::Call {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::CallValue {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::VirtualCall {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::Await {
                destination,
                target,
                unwind,
                ..
            }
            | Terminator::HeapCall {
                destination,
                target,
                unwind,
                ..
            } => std::iter::once((*target, local_of(destination)))
                .chain(unwind.map(|block| (block, None)))
                .collect(),
            Terminator::Spawn { future, resume, .. } => vec![(*resume, local_of(future))],
            Terminator::Return
            | Terminator::Unreachable
            | Terminator::Throw { .. }
            | Terminator::Rethrow { .. } => vec![],
        }
    };

    // The locals the runtime writes when it enters a handler, and the handler
    // each protected block traps to.
    let mut handler_defs: HashMap<BlockId, Vec<Local>> = HashMap::new();
    let mut trap_targets: HashMap<BlockId, Vec<BlockId>> = HashMap::new();
    for (handler, landing) in body.handlers() {
        let defs = handler_defs.entry(handler).or_default();
        defs.push(landing.error_local);
        defs.push(landing.context_local);
    }
    for block in &body.blocks {
        if let Some(handler) = block.unwind {
            trap_targets.entry(block.id).or_default().push(handler);
        }
    }

    // Transfer function, without checks: the checks run once at the fixpoint.
    // A store through a captured local's cell gives the binding its value.
    let transfer = |state: &mut State, kind: &crate::StatementKind| match kind {
        crate::StatementKind::Assign {
            destination: Place::Local(local),
            ..
        } => state.assigned[local.0] = true,
        crate::StatementKind::Assign {
            destination: Place::Deref(cell),
            ..
        } => {
            if let Some(local) = cell.local() {
                state.assigned[local.0] = true;
            }
        }
        crate::StatementKind::FreshCell { local, carry_value } => {
            state.celled[local.0] = true;
            // The new cell holds `null` unless the old value was carried.
            if !carry_value {
                state.assigned[local.0] = false;
            }
        }
        crate::StatementKind::Assign { .. }
        | crate::StatementKind::Drop(_)
        | crate::StatementKind::Intrinsic { .. }
        | crate::StatementKind::VirtualFieldStore { .. }
        | crate::StatementKind::StoreGlobal { .. }
        | crate::StatementKind::Nop => {}
    };

    let mut entry = State {
        assigned: vec![false; num_locals],
        celled: vec![false; num_locals],
    };
    for param in (1..=arity).map(Local) {
        entry.assigned[param.0] = true;
        entry.celled[param.0] = is_captured(param);
    }

    let mut state_in: Vec<Option<State>> = vec![None; body.blocks.len()];
    let mut worklist: VecDeque<BlockId> = VecDeque::new();
    join(body.entry, &entry, &mut state_in, &mut worklist);

    // A block's state at the end of its statements, from its entry state.
    let after_statements = |block: BlockId, state_in: &[Option<State>]| -> State {
        let mut state = state_in[block.0]
            .clone()
            .unwrap_or_else(|| unreachable!("only reached blocks are processed"));
        if let Some(defs) = handler_defs.get(&block) {
            for local in defs {
                state.assigned[local.0] = true;
            }
        }
        for stmt in &body.blocks[block.0].statements {
            transfer(&mut state, &stmt.kind);
        }
        state
    };

    while let Some(block) = worklist.pop_front() {
        let out = after_statements(block, &state_in);
        if let Some(handlers) = trap_targets.get(&block) {
            for handler in handlers {
                join(*handler, &out, &mut state_in, &mut worklist);
            }
        }
        if let Some(term) = &body.blocks[block.0].terminator {
            for (successor, def) in edges(term) {
                let mut edge_state = out.clone();
                if let Some(local) = def {
                    edge_state.assigned[local.0] = true;
                }
                join(successor, &edge_state, &mut state_in, &mut worklist);
            }
        }
    }

    // Checks, at the fixpoint, over every reached block.
    for (idx, block) in body.blocks.iter().enumerate() {
        let Some(mut state) = state_in[idx].clone() else {
            continue;
        };
        let block_id = BlockId(idx);
        if let Some(defs) = handler_defs.get(&block_id) {
            for local in defs {
                state.assigned[local.0] = true;
            }
        }
        let read_local = |state: &State, local: Local, what: &str| {
            check!(
                state.assigned[local.0],
                "{what} {local} in {block_id:?} of {name} before it is definitely assigned"
            );
            if is_captured(local) {
                check!(
                    state.celled[local.0],
                    "{what} captured {local} in {block_id:?} of {name} before its cell exists"
                );
            }
        };
        // A value read. A bare captured local or capture is a cell pointer,
        // which only a closure capture operand or a `FreshCell` may name.
        let read_place = |state: &State, place: &Place| {
            let mut place = place;
            loop {
                match place {
                    Place::Local(local) => {
                        check!(
                            !is_captured(*local),
                            "bare read of captured {local}'s pointer in {block_id:?} of {name}"
                        );
                        break read_local(state, *local, "read of");
                    }
                    Place::Capture(_) => {
                        check!(
                            false,
                            "bare read of a capture pointer in {block_id:?} of {name}"
                        );
                    }
                    Place::Deref(cell) => {
                        if let Some(local) = cell.local() {
                            read_local(state, local, "read through");
                        }
                        break;
                    }
                    Place::Field { base, .. } => place = base,
                    Place::Index { base, index, .. } => {
                        read_local(state, *index, "index read of");
                        place = base;
                    }
                }
            }
        };
        let read_operand = |state: &State, operand: &Operand| match operand {
            Operand::Copy(place) | Operand::Move(place) => read_place(state, place),
            Operand::Constant(_) => {}
        };
        // A destination: its projections are reads, and a captured local is
        // written only through its cell, which must exist.
        let write_place = |state: &State, place: &Place| match place {
            Place::Local(local) => check!(
                !is_captured(*local),
                "bare store to captured {local}'s pointer in {block_id:?} of {name}"
            ),
            Place::Deref(cell) => {
                if let Some(local) = cell.local() {
                    check!(
                        state.celled[local.0],
                        "write through captured {local} in {block_id:?} of {name} before its cell exists"
                    );
                }
            }
            Place::Capture(_) => {
                check!(
                    false,
                    "store to a bare capture pointer in {block_id:?} of {name}"
                );
            }
            Place::Field { .. } | Place::Index { .. } => read_place(state, place),
        };

        for stmt in &block.statements {
            match &stmt.kind {
                crate::StatementKind::Assign { destination, value } => {
                    match value {
                        // A capture operand is the cell pointer: it needs the
                        // cell, not a value in it.
                        crate::Rvalue::MakeClosure { captures, .. } => {
                            for capture in captures {
                                match capture {
                                    Operand::Copy(Place::Local(local))
                                    | Operand::Move(Place::Local(local)) => check!(
                                        state.celled[local.0],
                                        "closure captures {local} in {block_id:?} of {name} before its cell exists"
                                    ),
                                    Operand::Copy(Place::Capture(_))
                                    | Operand::Move(Place::Capture(_)) => {}
                                    Operand::Copy(_) | Operand::Move(_) | Operand::Constant(_) => {
                                        check!(
                                            false,
                                            "closure capture operand {capture:?} in {block_id:?} of {name} is not a cell pointer"
                                        );
                                    }
                                }
                            }
                        }
                        _ => memory::walk_rvalue_places(value, &mut |place| {
                            read_place(&state, place);
                        }),
                    }
                    write_place(&state, destination);
                }
                crate::StatementKind::FreshCell { local, carry_value } => {
                    check!(
                        is_captured(*local),
                        "fresh_cell on {local} in {block_id:?} of {name}, which no closure captures"
                    );
                    check!(
                        local.0 > arity,
                        "fresh_cell on parameter {local} in {block_id:?} of {name}; parameters are celled at entry"
                    );
                    if *carry_value {
                        read_local(&state, *local, "carrying re-cell of");
                    }
                }
                crate::StatementKind::Drop(place) => read_place(&state, place),
                crate::StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        read_operand(&state, arg);
                    }
                }
                crate::StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    read_operand(&state, receiver);
                    read_operand(&state, value);
                }
                crate::StatementKind::StoreGlobal { value, .. } => read_operand(&state, value),
                crate::StatementKind::Nop => {}
            }
            transfer(&mut state, &stmt.kind);
        }

        match block.terminator.as_ref() {
            Some(Terminator::Branch { condition, .. }) => read_operand(&state, condition),
            Some(Terminator::NarrowBind { source, .. }) => read_operand(&state, source),
            Some(Terminator::Switch { discriminant, .. }) => read_operand(&state, discriminant),
            Some(Terminator::Return) => read_local(&state, Local(0), "return of"),
            Some(
                Terminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                }
                | Terminator::CallValue {
                    callee,
                    args,
                    destination,
                    ..
                },
            ) => {
                read_operand(&state, callee);
                for arg in args {
                    read_operand(&state, arg);
                }
                write_place(&state, destination);
            }
            Some(Terminator::VirtualCall {
                args, destination, ..
            }) => {
                for arg in args {
                    read_operand(&state, arg);
                }
                write_place(&state, destination);
            }
            Some(Terminator::HeapCall {
                type_args,
                args,
                destination,
                ..
            }) => {
                for ta in type_args {
                    read_operand(&state, ta);
                }
                for arg in args {
                    read_operand(&state, arg);
                }
                write_place(&state, destination);
            }
            Some(Terminator::Spawn { plan, future, .. }) => {
                read_operand(&state, plan);
                write_place(&state, future);
            }
            Some(Terminator::Await {
                future,
                destination,
                ..
            }) => {
                read_place(&state, future);
                write_place(&state, destination);
            }
            Some(Terminator::Throw { value }) => read_operand(&state, value),
            Some(Terminator::Rethrow { value, context }) => {
                read_operand(&state, value);
                read_operand(&state, context);
            }
            Some(Terminator::Goto { .. } | Terminator::Unreachable) | None => {}
        }
    }
}

// ============================================================================
// Phase 3: RPO block reordering
// ============================================================================

/// Phase 3: Reorder blocks into reverse-post-order.
///
/// After dead block elimination (Phase 1), blocks are densely packed but their
/// IDs still follow allocation order rather than execution order. RPO reordering
/// ensures that `bb0 → bb1 → bb2 → ...` corresponds to typical execution flow,
/// making the MIR output much more readable.
fn reorder_blocks_rpo(body: &mut MirFunctionBody) {
    let num_blocks = body.blocks.len();
    if num_blocks <= 1 {
        return;
    }

    // Compute RPO via iterative DFS. Seed with entry AND exception handler
    // blocks (reachable at runtime via exception table, not CFG edges).
    let mut visited = vec![false; num_blocks];
    let mut post_order: Vec<BlockId> = Vec::with_capacity(num_blocks);
    let mut stack: Vec<(BlockId, bool)> = vec![(body.entry, false)];
    for (handler, _) in body.handlers() {
        stack.push((handler, false));
    }

    while let Some((block_id, processed)) = stack.pop() {
        if processed {
            post_order.push(block_id);
            continue;
        }
        if visited[block_id.0] {
            continue;
        }
        visited[block_id.0] = true;
        stack.push((block_id, true)); // push for post-order recording

        if let Some(term) = &body.blocks[block_id.0].terminator {
            // Push successors in reverse order so first successor is visited first
            let succs = term.successors();
            for &succ in succs.iter().rev() {
                if !visited[succ.0] {
                    stack.push((succ, false));
                }
            }
        }
    }

    // Reverse post_order to get RPO
    post_order.reverse();

    // Check if already in RPO order (optimization: skip rewriting if nothing changes)
    let already_ordered = post_order.iter().enumerate().all(|(i, b)| b.0 == i);
    if already_ordered && post_order.len() == num_blocks {
        return;
    }

    // Build old -> new mapping
    let mut old_to_new: Vec<Option<BlockId>> = vec![None; num_blocks];
    for (new_idx, &old_id) in post_order.iter().enumerate() {
        old_to_new[old_id.0] = Some(BlockId(new_idx));
    }

    // Reorder blocks and rewrite internal BlockId references
    let mut new_blocks: Vec<BasicBlock> = Vec::with_capacity(post_order.len());
    for &old_id in &post_order {
        let mut block = body.blocks[old_id.0].clone();
        block.id = old_to_new[old_id.0].unwrap();
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        new_blocks.push(block);
    }

    // Rewrite entry
    body.entry = old_to_new[body.entry.0].expect("entry must be in RPO");

    for block in &mut new_blocks {
        rewrite_handler_refs(block, &old_to_new);
    }

    body.blocks = new_blocks;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Constant, LocalDecl, Rvalue, Statement, StatementKind};

    /// A body whose only local (the return place) is declared `ty`.
    fn body_of(ty: crate::RuntimeTy) -> MirFunctionBody {
        let mut block = BasicBlock::new(BlockId(0));
        block.terminator = Some(Terminator::Return);
        MirFunctionBody {
            blocks: vec![block],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![LocalDecl {
                name: None,
                ty,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
        }
    }

    #[test]
    fn carrier_classes_are_no_local_types() {
        let db = salsa::DatabaseImpl::default();
        let root = |name: &str, kind| {
            baml_base::SourceRoot::new(
                &db,
                kind,
                Some(baml_base::Name::new(name)),
                Vec::new(),
                None,
                Vec::new(),
            )
        };
        let baml = root("baml", baml_base::SourceRootKind::Stdlib);
        let user = root("user", baml_base::SourceRootKind::Workspace);
        let lang = baml_base::LangRoots::default().with(baml_base::LangPackage::Baml, baml);
        let mut decls: Vec<baml_type::DeclName> = Vec::new();
        let mut class = |root, name: &str, args: Vec<crate::RuntimeTy>| {
            let id = crate::TypeDefId::new(u32::try_from(decls.len()).unwrap());
            decls.push(baml_type::DeclName::in_root(
                root,
                Vec::new(),
                baml_base::Name::new(name),
            ));
            crate::RuntimeTy::Class(id, args.into())
        };
        let baml_float = class(baml, "Float", vec![]);
        let baml_array_int = class(baml, "Array", vec![crate::RuntimeTy::Int]);
        let user_array_int = class(user, "Array", vec![crate::RuntimeTy::Int]);
        let baml_array_empty = class(baml, "Array", vec![]);
        let verify = |ty| {
            std::panic::catch_unwind(|| {
                verify_no_carrier_classes(
                    &body_of(ty),
                    lang,
                    &|id| decls.get(id.raw() as usize).cloned(),
                    &|ty| format!("{ty:?}"),
                    &"f",
                );
            })
            .is_ok()
        };

        // `baml.Float` IS `float`, and `baml.Array<T>` IS `T[]`, however deep.
        assert!(!verify(baml_float));
        assert!(!verify(crate::RuntimeTy::List(Box::new(baml_array_int))));
        // A user's own `class Array<T>` is nominal, and so is the carrier
        // applied at another arity, which the checker has already refused.
        assert!(verify(user_array_int));
        assert!(verify(baml_array_empty));
        assert!(verify(crate::RuntimeTy::Float));
    }

    #[test]
    fn reassigned_parameter_copies_stop_at_source_or_destination_writes() {
        for write in [None, Some(Local(1)), Some(Local(2))] {
            let assign = |local, operand| Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(local),
                    value: Rvalue::Use(operand),
                },
                span: None,
            };
            let mut block = BasicBlock::new(BlockId(0));
            block.statements = vec![
                assign(Local(1), Operand::Constant(Constant::Int(7))),
                assign(Local(2), Operand::copy_local(Local(1))),
            ];
            if let Some(local) = write {
                block
                    .statements
                    .push(assign(local, Operand::Constant(Constant::Int(9))));
            }
            block
                .statements
                .push(assign(Local(0), Operand::copy_local(Local(2))));
            block.terminator = Some(Terminator::Return);
            let mut body = MirFunctionBody {
                blocks: vec![block],
                entry: BlockId(0),
                captures: Vec::new(),
                locals: [None, Some("parameter"), None]
                    .into_iter()
                    .map(|name| LocalDecl {
                        name: name.map(baml_base::Name::new),
                        ty: crate::RuntimeTy::int(),
                        span: None,
                        scope_span: None,
                        is_captured: false,
                        maybe_omitted: false,
                        checked_unknown: false,
                    })
                    .collect(),
            };
            propagate_block_param_copies(&mut body, 1);
            let expected = if write.is_none() { Local(1) } else { Local(2) };
            assert!(
                matches!(
                    &body.blocks[0].statements.last().unwrap().kind,
                    StatementKind::Assign {
                        value: Rvalue::Use(Operand::Copy(Place::Local(local))),
                        ..
                    } if *local == expected
                ),
                "write to {write:?}"
            );
        }
    }

    #[test]
    fn nested_field_projection_through_type_alias_verifies() {
        use baml_base::{FileId, SourceFile, SourceRoot, SourceRootKind, SourceRootTable};
        use baml_compiler2_hir::item_data::file_functions;
        use salsa::Setter;

        #[salsa::db]
        #[derive(Clone, Default)]
        struct AliasTestDb {
            storage: salsa::Storage<Self>,
            roots: Option<SourceRootTable>,
        }

        #[salsa::db]
        impl salsa::Database for AliasTestDb {}

        #[salsa::db]
        impl baml_compiler2_hir::Db for AliasTestDb {
            fn source_roots(&self) -> SourceRootTable {
                self.roots.expect("roots initialized")
            }
        }

        #[salsa::db]
        impl crate::Db for AliasTestDb {}

        let source = r#"
class Inner {
    x: int
}

type InnerAlias = Inner

class Outer {
    inner: InnerAlias
}

function read_nested(o: Outer) -> int {
    o.inner.x
}

function write_nested(o: Outer) -> int {
    o.inner.x = 42;
    o.inner.x
}

function scalar_replaced_alias() -> int {
    let o = Outer { inner: Inner { x: 1 } };
    o.inner = Inner { x: 2 };
    o.inner.x
}
"#;
        let mut db = AliasTestDb::default();
        let root = SourceRoot::new(
            &db,
            SourceRootKind::Workspace,
            Some(baml_base::Name::new("user")),
            Vec::new(),
            None,
            Vec::new(),
        );
        let file = SourceFile::new(
            &db,
            source.to_string(),
            baml_base::SourcePath::new("test.baml").unwrap(),
            FileId::new(0),
            root,
        );
        root.set_files(&mut db).to(vec![file]);
        db.roots = Some(SourceRootTable::new(&db, vec![root]));

        for opt in [crate::OptLevel::Zero, crate::OptLevel::Two] {
            let module = crate::lower_package(&db, root, opt)
                .as_ref()
                .expect("lowering through type alias succeeds");
            for &func in file_functions(&db, file) {
                let func_id = crate::func_id_for_function(&db, root, func)
                    .expect("function has local FuncId");
                let mir = &module.funcs.locals()[func_id.raw() as usize].body;
                assert!(
                    matches!(mir.kind, crate::MirFunctionKind::Bytecode(_)),
                    "expected bytecode body at {opt:?}"
                );
            }
        }
    }
}

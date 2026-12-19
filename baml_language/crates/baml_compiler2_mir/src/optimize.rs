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

pub(crate) fn optimize_function(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
    opt: crate::OptLevel,
) {
    let arity = func.arity;
    let MirFunctionKind::Bytecode(body) = &mut func.kind else {
        return;
    };
    optimize_body(
        body,
        arity,
        opt,
        (opt >= crate::OptLevel::Two).then_some(&mut *interner),
    );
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

pub fn resolve_dispatches(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
) -> bool {
    let Some(file) = interner.inline_callee_file(callee) else {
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
        std::panic::resume_unwind(panic)
    };
    #[expect(
        clippy::print_stderr,
        reason = "the report a compile that stops here leaves"
    )]
    {
        eprintln!("{}", wrong_mir_report(lookup, subject, broken));
    }
    if !baml_env::unsafe_compilation() {
        std::panic::resume_unwind(panic);
    }
}

fn wrong_mir_report<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: contract::Subject<'_>,
    broken: &str,
) -> String {
    let db = lookup.db();
    let contract::Subject::Function { callee, function } = subject;
    let name = lookup.func_display_name(callee.root_func());
    let file = lookup.inline_callee_file(callee);
    let declared = file
        .zip(enclosing_function(lookup, callee))
        .map(|(file, function)| {
            let span = baml_compiler2_hir::item_data::function_source_map(db, function).span;
            let (start, end) = (usize::from(span.start()), usize::from(span.end()));
            let text = file.text(db);
            (text[..start].matches('\n').count() + 1, &text[start..end])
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
    if baml_env::unsafe_compilation() {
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
            InlineCallee::Synthetic { .. } => None,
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

pub(crate) fn enclosing_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    lookup.enclosing_function(callee)
}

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

pub(crate) fn optimize_function_body(
    interner: &mut ModuleInterner<'_>,
    body: &mut MirFunctionBody,
    opt: crate::OptLevel,
    file: baml_base::SourceFile,
) {
    optimize_body(body, 0, opt, None);
    let frame = crate::dispatch::Frame::of(interner.db(), None, file);
    while crate::dispatch::resolve_dispatches(interner, &frame, body)
        || call_known_functions(interner, body, 0)
    {
        optimize_body(body, 0, opt, None);
    }
    let facts = baml_compiler2_hir_ty::facts::Facts::new(interner.db(), BcuLookup::root(interner));
    settle_type_changes(interner, &facts, body);
}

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

fn eliminate_dead_blocks(body: &mut MirFunctionBody) {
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

    if reachable.len() == body.blocks.len() {
        return;
    }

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

    for block in &mut new_blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        rewrite_handler_refs(block, &old_to_new);
    }

    body.entry = old_to_new[body.entry.0].expect("entry block must be reachable");

    body.blocks = new_blocks;
}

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

fn rewrite_handler_refs(block: &mut BasicBlock, map: &[Option<BlockId>]) {
    let remap = |handler: BlockId| {
        map[handler.0].unwrap_or_else(|| {
            unreachable!("{handler:?} is a handler of a kept block but was removed")
        })
    };
    block.unwind = block.unwind.map(remap);
    block.handling = block.handling.map(remap);
}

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

fn merge_passthrough_blocks(body: &mut MirFunctionBody) {
    let mut redirect: HashMap<BlockId, BlockId> = HashMap::new();
    for block in &body.blocks {
        if !block.statements.is_empty() {
            continue;
        }
        if let Some(Terminator::Goto { target }) = &block.terminator {
            if block.id != body.entry && block.landing.is_none() {
                redirect.insert(block.id, *target);
            }
        }
    }

    if redirect.is_empty() {
        return;
    }

    let mut resolved: HashMap<BlockId, BlockId> = HashMap::new();
    for &src in redirect.keys() {
        let mut target = redirect[&src];
        let mut visited = HashSet::new();
        visited.insert(src);
        while let Some(&next) = redirect.get(&target) {
            if !visited.insert(target) {
                break;
            }
            target = next;
        }
        resolved.insert(src, target);
    }

    for block in &mut body.blocks {
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator_with_map(term, &resolved);
        }
    }

    if let Some(&new_entry) = resolved.get(&body.entry) {
        body.entry = new_entry;
    }

    eliminate_dead_blocks(body);
}

fn collect_place_bound_locals(body: &MirFunctionBody) -> HashSet<Local> {
    fn scan_place(p: &Place, set: &mut HashSet<Local>) {
        match p {
            Place::Local(_) => {}
            Place::Capture(_) => {}
            Place::Deref(cell) => set.extend(cell.local()),
            Place::Field { base, .. } => {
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
            | crate::Rvalue::CurrentPackage
            | crate::Rvalue::MakeGenericFunction { .. } => {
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
                    scan_place_read(future, &mut set);
                    scan_place(destination, &mut set);
                }
                Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
            }
        }
    }

    set
}

fn count_local_defs(body: &MirFunctionBody) -> Vec<usize> {
    let mut defs = vec![0usize; body.locals.len()];
    for (_, landing) in body.handlers() {
        defs[landing.error_local.0] += 1;
        defs[landing.context_local.0] += 1;
    }

    for block in &body.blocks {
        for stmt in &block.statements {
            if let crate::StatementKind::Assign { destination, .. } = &stmt.kind {
                if let Some(local) = destination.base_local() {
                    defs[local.0] += 1;
                }
            }
        }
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

    for (_, local) in body.unwind_error_locals() {
        uses[local.0] += 1;
    }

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
        | crate::Rvalue::CurrentPackage
        | crate::Rvalue::MakeGenericFunction { .. } => {
        }
    }
}

fn count_in_statement(stmt: &crate::Statement, uses: &mut [usize]) {
    match &stmt.kind {
        crate::StatementKind::Assign { destination, value } => {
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
            count_in_place(future, uses);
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

fn propagate_copies(body: &mut MirFunctionBody, arity: usize) {
    propagate_block_param_copies(body, arity);
    let uses = count_local_uses(body);
    let defs = count_local_defs(body);
    let place_bound = collect_place_bound_locals(body);
    let mut subst: HashMap<Local, Operand> = HashMap::new();

    for block in &body.blocks {
        for stmt in &block.statements {
            if let crate::StatementKind::Assign {
                destination: Place::Local(dest),
                value: crate::Rvalue::Use(operand),
            } = &stmt.kind
            {
                if body.locals[dest.0].name.is_some() {
                    continue;
                }

                debug_assert!(
                    !body.locals[dest.0].is_captured,
                    "bare store to captured {dest}"
                );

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
                        debug_assert!(
                            !body.locals[src.0].is_captured,
                            "bare read of captured {src}"
                        );
                        subst.insert(*dest, Operand::Copy(Place::Local(*src)));
                    }
                    Operand::Constant(c) if uses[dest.0] == 1 && !place_bound.contains(dest) => {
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

    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            apply_subst_to_statement(stmt, &subst);
        }
        if let Some(term) = &mut block.terminator {
            apply_subst_to_terminator(term, &subst);
        }
    }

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
            if let Some(new_op) = subst.get(l).cloned() {
                *op = new_op;
            }
        }
        Operand::Copy(p) | Operand::Move(p) => {
            apply_subst_to_place_locals(p, subst);
        }
        Operand::Constant(_) => {}
    }
}

fn apply_subst_to_place_locals(p: &mut Place, subst: &HashMap<Local, Operand>) {
    match p {
        Place::Local(l) => {
            if let Some(Operand::Copy(Place::Local(new_l)) | Operand::Move(Place::Local(new_l))) =
                subst.get(l)
            {
                *l = *new_l;
            }
        }
        Place::Capture(_) => {
        }
        Place::Deref(cell) => {
            if let Some(local) = cell.local() {
                debug_assert!(!subst.contains_key(&local), "substituting captured {local}");
            }
        }
        Place::Field { base, .. } => {
            apply_subst_to_place_locals(base, subst);
        }
        Place::Index { base, index, .. } => {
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
        | crate::Rvalue::CurrentPackage
        | crate::Rvalue::MakeGenericFunction { .. } => {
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
        Terminator::Await { future, .. } => {
            apply_subst_to_place_locals(future, subst);
        }
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
    }
}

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
                statements.push(crate::Statement {
                    kind: crate::StatementKind::Drop(Place::Local(local)),
                    span,
                });
                uses[local.0] += 1;
            }
        }
        block.statements = statements;
    }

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
                uses[l.0] = uses[l.0].max(1);
            }
        }
    }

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

    if new_locals.len() == body.locals.len() {
        return;
    }

    for block in &mut body.blocks {
        block.statements.retain(|stmt| {
            if let crate::StatementKind::Assign {
                destination: Place::Local(l),
                ..
            } = &stmt.kind
            {
                old_to_new[l.0].is_some()
            } else {
                true
            }
        });
    }

    for block in &mut body.blocks {
        for stmt in &mut block.statements {
            rewrite_locals_in_statement(stmt, &old_to_new);
        }
        if let Some(term) = &mut block.terminator {
            rewrite_locals_in_terminator(term, &old_to_new);
        }
    }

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
        | crate::Rvalue::CurrentPackage
        | crate::Rvalue::MakeGenericFunction { .. } => {
        }
    }
}

fn rewrite_locals_in_statement(stmt: &mut crate::Statement, map: &[Option<Local>]) {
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

fn rewrite_locals_in_terminator(term: &mut Terminator, map: &[Option<Local>]) {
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
                | crate::Rvalue::CurrentPackage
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

    for (idx, block) in body.blocks.iter().enumerate() {
        assert!(
            block.id == BlockId(idx),
            "block id/index mismatch in {}: block.id={:?}, index=bb{}",
            name,
            block.id,
            idx,
        );
    }

    for block in &body.blocks {
        assert!(
            block.terminator.is_some(),
            "unterminated block {:?} in MIR function {}",
            block.id,
            name,
        );
    }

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
                    break;
                }
                Place::Deref(cell) => {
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
                        | crate::Rvalue::CurrentPackage
                        | crate::Rvalue::MakeGenericFunction { .. } => {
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
                crate::StatementKind::Nop => {}
            }
        }
    }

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

    assert!(
        body.entry.0 < num_blocks,
        "entry block {:?} out of range in MIR function {}",
        body.entry,
        name,
    );

    verify_definite_assignment(lookup, body, inline_scopes, arity, name);

    if let Err(blocks) = crate::reducible::check(body) {
        panic!(
            "irreducible control flow in MIR function {name}: a cycle with more than one entry \
             among {blocks:?}",
        );
    }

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

    let viewpoint = baml_compiler2_hir_ty::render::Viewpoint::canonical(db);
    verify_no_carrier_classes(
        body,
        baml_compiler2_hir::package::lang_roots(db),
        &|id| lookup.resolve_type_def(id),
        &|ty| baml_type::Ty::from(&lookup.resolve_runtime_ty(ty)).render_with(&viewpoint),
        name,
    );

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

    verify_operand_types(lookup, body, name);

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

fn exact_type_fits(wanted: &DeclRuntimeTy, held: &DeclRuntimeTy) -> Option<bool> {
    use baml_type::RuntimeTy;
    if matches!(held, RuntimeTy::Literal(..) | RuntimeTy::Never) {
        return None;
    }
    (is_exact_type(wanted) && is_exact_type(held)).then(|| wanted == held)
}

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

fn reorder_blocks_rpo(body: &mut MirFunctionBody) {
    let num_blocks = body.blocks.len();
    if num_blocks <= 1 {
        return;
    }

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
        stack.push((block_id, true));

        if let Some(term) = &body.blocks[block_id.0].terminator {
            let succs = term.successors();
            for &succ in succs.iter().rev() {
                if !visited[succ.0] {
                    stack.push((succ, false));
                }
            }
        }
    }

    post_order.reverse();

    let already_ordered = post_order.iter().enumerate().all(|(i, b)| b.0 == i);
    if already_ordered && post_order.len() == num_blocks {
        return;
    }

    let mut old_to_new: Vec<Option<BlockId>> = vec![None; num_blocks];
    for (new_idx, &old_id) in post_order.iter().enumerate() {
        old_to_new[old_id.0] = Some(BlockId(new_idx));
    }

    let mut new_blocks: Vec<BasicBlock> = Vec::with_capacity(post_order.len());
    for &old_id in &post_order {
        let mut block = body.blocks[old_id.0].clone();
        block.id = old_to_new[old_id.0].unwrap();
        if let Some(term) = &mut block.terminator {
            rewrite_block_ids_in_terminator(term, &old_to_new);
        }
        new_blocks.push(block);
    }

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

        assert!(!verify(baml_float));
        assert!(!verify(crate::RuntimeTy::List(Box::new(baml_array_int))));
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

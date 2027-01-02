//! Post-lowering MIR optimization passes.
//!
//! Runs after `MirBuilder::build()` and performs:
//! 1. CFG cleanup, copy propagation, and dead store/local elimination to convergence
//! 2. RPO block reordering

use std::{
    collections::{HashMap, HashSet, VecDeque},
    convert::Infallible,
    fmt,
    ops::ControlFlow,
};

pub(crate) use baml_bcu::mir::passes::{rewrite_locals_in_statement, rewrite_locals_in_terminator};
use baml_bcu::mir::{
    passes::{
        cleanup::{
            eliminate_dead_blocks, eliminate_dead_locals, merge_passthrough_blocks,
            propagate_copies, reorder_blocks_rpo,
        },
        count_local_defs, count_local_uses, values,
    },
    visit::{LocalUse, MirVisitor, PlaceUse},
};
use baml_compiler2_hir::loc::{DeclRef, FunctionLoc};

use crate::{
    BcuLookup, BlockId, CellId, DeclRuntimeTy, InlineCallee, Local, MirFunction, MirFunctionBody,
    MirFunctionKind, ModuleInterner, Operand, Place, ResolvedFunc, Terminator, memory,
};

pub(crate) mod contract;
mod narrowing;

pub(crate) fn optimize_function(
    interner: &mut ModuleInterner<'_>,
    callee: &InlineCallee,
    func: &mut MirFunction,
    opt: crate::OptLevel,
) {
    let arity = func.arity;
    let enclosing = enclosing_function(interner, callee);
    let MirFunctionKind::Bytecode(body) = &mut func.kind else {
        return;
    };
    insert_pending_drop_drains(interner, enclosing, body);
    optimize_body(body, arity, opt);
    while resolve_dispatches(interner, callee, func)
        || match &mut func.kind {
            MirFunctionKind::Bytecode(body) => {
                call_known_functions(interner, enclosing, body, arity)
            }
            MirFunctionKind::Builtin { .. } => false,
        }
    {
        if let MirFunctionKind::Bytecode(body) = &mut func.kind {
            optimize_body(body, arity, opt);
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

fn wrong_mir_report<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: contract::Subject<'_>,
    broken: &str,
) -> String {
    let db = lookup.db();
    let contract::Subject::Function { callee, function } = subject;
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

pub fn verify<'db>(lookup: &(impl BcuLookup<'db> + ?Sized), subject: contract::Subject<'_>) {
    verify_rules(lookup, subject, contract::Rule::is_asserted);
}

/// [`verify`] for a function of a linked program, of which fewer contract
/// rules [hold](contract::Rule::is_asserted_when_linked).
pub fn verify_linked<'db>(lookup: &(impl BcuLookup<'db> + ?Sized), subject: contract::Subject<'_>) {
    verify_rules(lookup, subject, contract::Rule::is_asserted_when_linked);
}

fn verify_rules<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: contract::Subject<'_>,
    is_asserted: fn(contract::Rule) -> bool,
) {
    let db = lookup.db();
    let contract::Subject::Function {
        callee,
        function: func,
    } = subject;
    if let MirFunctionKind::Bytecode(body) = &func.kind {
        let generics = match callee.root_func().and_then(|id| lookup.resolve_func(id)) {
            Some(ResolvedFunc::Function(baml_compiler2_hir::loc::DeclRef::Source(function))) => {
                baml_compiler2_hir_ty::lower::function_generic_frame(db, function)
            }
            Some(ResolvedFunc::AutoClone { impl_loc, .. }) => {
                baml_compiler2_hir_ty::impls::impl_facts(db, impl_loc)
                    .resolved()
                    .map(|h| h.generic_params.iter().map(|(p, _)| p.clone()).collect())
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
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
    contract::assert_rules(lookup, subject, is_asserted);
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
    insert_pending_drop_drains(interner, None, body);
    optimize_body(body, 0, opt);
    let frame = crate::dispatch::Frame::of(interner.db(), None, file);
    while crate::dispatch::resolve_dispatches(interner, &frame, body)
        || call_known_functions(interner, None, body, 0)
    {
        optimize_body(body, 0, opt);
    }
    let facts = baml_compiler2_hir_ty::facts::Facts::new(interner.db(), BcuLookup::root(interner));
    settle_type_changes(interner, &facts, body);
}

fn is_pending_drop_helper_ref(
    db: &dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'_>,
) -> bool {
    const HELPERS: &[&str] = &[
        "_drain_pending_drops",
        "_drop_dynamic",
        "_drop_step",
        "_has_pending_drops",
        "_pop_pending_drop",
    ];
    HELPERS.iter().any(|name| {
        baml_compiler2_hir_ty::callable::lang_function(db, baml_base::LangPackage::Baml, &[], name)
            == Some(func)
    })
}

fn is_pending_drop_helper(db: &dyn crate::Db, func: FunctionLoc<'_>) -> bool {
    is_pending_drop_helper_ref(db, DeclRef::Source(func))
}

fn is_rust_function(
    db: &dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'_>,
) -> bool {
    match func {
        DeclRef::Source(fl) => matches!(
            baml_compiler2_hir::body::function_body(db, fl),
            baml_compiler2_hir::body::FunctionBody::Builtin(
                baml_compiler2_ast::BuiltinKind::Vm | baml_compiler2_ast::BuiltinKind::Io
            )
        ),
        DeclRef::External(ext) => {
            let row = baml_compiler2_hir_ty::extern_loc::extern_function_row(db, ext);
            matches!(
                row.builtin_kind,
                Some(baml_compiler2_ast::BuiltinKind::Vm | baml_compiler2_ast::BuiltinKind::Io)
            )
        }
    }
}

fn block_starts_with_has_pending_drops(body: &MirFunctionBody, block: BlockId) -> bool {
    use baml_bcu::mir::{InPlaceMutHeapOp, InlineHeapOp, Rvalue, StatementKind};
    body.blocks
        .get(block.0)
        .and_then(|bb| {
            bb.statements
                .iter()
                .find(|s| !matches!(s.kind, StatementKind::Nop))
        })
        .is_some_and(|stmt| {
            matches!(
                stmt.kind,
                StatementKind::Assign {
                    value: Rvalue::Heap {
                        op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::HasPendingDrops),
                        ..
                    },
                    ..
                }
            )
        })
}

fn block_is_empty_unreachable(body: &MirFunctionBody, block: BlockId) -> bool {
    body.blocks.get(block.0).is_some_and(|bb| {
        bb.statements
            .iter()
            .all(|s| matches!(s.kind, baml_bcu::mir::StatementKind::Nop))
            && matches!(bb.terminator, Some(Terminator::Unreachable))
    })
}

fn block_has_array_index_store(body: &MirFunctionBody, bi: usize) -> bool {
    use baml_bcu::mir::{IndexKind, StatementKind};
    body.blocks[bi].statements.iter().any(|stmt| {
        matches!(
            stmt.kind,
            StatementKind::Assign {
                destination: Place::Index {
                    kind: IndexKind::Array,
                    ..
                },
                ..
            }
        )
    })
}

/// Inserts predicted-not-taken `heap.has_pending_drops()` checks and
/// `baml._drain_pending_drops()` calls on both the normal-return edge and the
/// unwind edge of:
/// - every `Terminator::HeapCall` whose op can enqueue pending drops,
/// - every `Terminator::CallDynamic`,
/// - every `Terminator::Call` to a `rust function` (`BuiltinKind::Vm | Io`),
///
/// and on the unwind edge of every block containing a `Place::Index { kind: Array }`
/// store (whose OOB panic may enqueue the stored value into `pending_drops`).
///
/// Idempotent: skips any edge whose target/unwind already begins with
/// `InPlaceMutHeapOp::HasPendingDrops`.
pub(crate) fn insert_pending_drop_drains(
    interner: &mut ModuleInterner<'_>,
    enclosing: Option<FunctionLoc<'_>>,
    body: &mut MirFunctionBody,
) {
    use baml_bcu::mir::{
        BasicBlock, Constant, InPlaceMutHeapOp, InlineHeapOp, Landing, LocalDecl, RuntimeTy,
        Rvalue, Statement, StatementKind,
    };

    let db = interner.db();
    if enclosing.is_some_and(|f| is_pending_drop_helper(db, f)) {
        return;
    }

    let term_sites: Vec<usize> = body
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(bi, bb)| {
            let (target, unwind) = match &bb.terminator {
                Some(Terminator::HeapCall {
                    op, target, unwind, ..
                }) if op.can_push_pending_drops() => (*target, *unwind),
                Some(Terminator::CallDynamic { target, unwind, .. }) => (*target, *unwind),
                Some(Terminator::Call {
                    callee: Operand::Constant(Constant::Function(fid)),
                    target,
                    unwind,
                    ..
                }) if interner.resolve_function_ref(*fid).is_some_and(|f| {
                    is_rust_function(db, f) && !is_pending_drop_helper_ref(db, f)
                }) =>
                {
                    (*target, *unwind)
                }
                _ => return None,
            };
            let already_instrumented = if block_is_empty_unreachable(body, target) {
                unwind
                    .or(bb.unwind)
                    .is_some_and(|u| block_starts_with_has_pending_drops(body, u))
            } else {
                block_starts_with_has_pending_drops(body, target)
            };
            (!already_instrumented).then_some(bi)
        })
        .collect();

    let array_store_unwind_sites: Vec<usize> = (0..body.blocks.len())
        .filter(|&bi| {
            block_has_array_index_store(body, bi)
                && body.blocks[bi]
                    .unwind
                    .is_none_or(|u| !block_starts_with_has_pending_drops(body, u))
        })
        .collect();

    if term_sites.is_empty() && array_store_unwind_sites.is_empty() {
        return;
    }

    let Some(drain_fn) = baml_compiler2_hir_ty::callable::lang_function(
        db,
        baml_base::LangPackage::Baml,
        &[],
        "_drain_pending_drops",
    ) else {
        return;
    };
    let Some(ctx_class) = baml_compiler2_hir_ty::layout::lang_class(
        db,
        baml_base::LangPackage::Baml,
        &["errors"],
        "Context",
    ) else {
        return;
    };
    let drain_fn_id = interner.intern_func(drain_fn);
    let ctx_tid = interner.intern_class(ctx_class);
    let ctx_ty = RuntimeTy::Class(ctx_tid, Box::new([]));

    let push_local = |locals: &mut Vec<LocalDecl>, ty: RuntimeTy| -> Local {
        let id = Local(locals.len());
        locals.push(LocalDecl {
            name: None,
            ty,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta: (),
        });
        id
    };

    let build_unwind_drain_pad = |body: &mut MirFunctionBody,
                                  orig_unwind: Option<BlockId>,
                                  orig_inline: Option<baml_bcu::mir::InlineScopeId>|
     -> BlockId {
        let err_local = push_local(&mut body.locals, RuntimeTy::Unknown);
        let ctx_local = push_local(&mut body.locals, ctx_ty.clone());
        let u_has_local = push_local(&mut body.locals, RuntimeTy::Bool);
        let u_drain_res = push_local(&mut body.locals, RuntimeTy::Null);

        let bb_unwind_pad_id = BlockId(body.blocks.len());
        let bb_unwind_drain_id = BlockId(body.blocks.len() + 1);
        let bb_rethrow_id = BlockId(body.blocks.len() + 2);

        let mut bb_unwind_pad = BasicBlock::new(bb_unwind_pad_id);
        bb_unwind_pad.unwind = orig_unwind;
        bb_unwind_pad.handling = Some(bb_unwind_pad_id);
        bb_unwind_pad.landing = Some(Landing {
            error_local: err_local,
            context_local: ctx_local,
        });
        bb_unwind_pad.shielded = true;
        bb_unwind_pad.inline = orig_inline;
        bb_unwind_pad.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(u_has_local),
                value: Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::HasPendingDrops),
                    args: Vec::new(),
                },
            },
            span: None,
        });
        bb_unwind_pad.terminator = Some(Terminator::Branch {
            condition: Operand::Copy(Place::Local(u_has_local)),
            then_block: bb_unwind_drain_id,
            else_block: bb_rethrow_id,
        });

        let mut bb_unwind_drain = BasicBlock::new(bb_unwind_drain_id);
        bb_unwind_drain.unwind = orig_unwind;
        bb_unwind_drain.handling = Some(bb_unwind_pad_id);
        bb_unwind_drain.shielded = true;
        bb_unwind_drain.inline = orig_inline;
        bb_unwind_drain.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(drain_fn_id)),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(u_drain_res),
            target: bb_rethrow_id,
            unwind: orig_unwind,
        });

        let mut bb_rethrow = BasicBlock::new(bb_rethrow_id);
        bb_rethrow.unwind = orig_unwind;
        bb_rethrow.handling = Some(bb_unwind_pad_id);
        bb_rethrow.shielded = true;
        bb_rethrow.inline = orig_inline;
        bb_rethrow.terminator = Some(Terminator::Rethrow {
            value: Operand::Copy(Place::Local(err_local)),
            context: Operand::Copy(Place::Local(ctx_local)),
        });

        body.blocks.push(bb_unwind_pad);
        body.blocks.push(bb_unwind_drain);
        body.blocks.push(bb_rethrow);
        bb_unwind_pad_id
    };

    for bi in term_sites {
        let (orig_target, orig_unwind, orig_handling, orig_shielded, orig_inline) = {
            let bb = &body.blocks[bi];
            let (target, unwind) = match &bb.terminator {
                Some(
                    Terminator::HeapCall { target, unwind, .. }
                    | Terminator::CallDynamic { target, unwind, .. }
                    | Terminator::Call { target, unwind, .. },
                ) => (*target, *unwind),
                _ => continue,
            };
            (
                target,
                unwind.or(bb.unwind),
                bb.handling,
                bb.shielded,
                bb.inline,
            )
        };

        // 1. Normal-return predicted-not-taken drain (skip when `orig_target` is an empty
        //    `unreachable` block for a `never`-returning call, preserving the MIR verifier
        //    invariant that `never` calls continue directly to `unreachable`):
        let new_target = if block_is_empty_unreachable(body, orig_target) {
            orig_target
        } else {
            let has_local = push_local(&mut body.locals, RuntimeTy::Bool);
            let drain_res = push_local(&mut body.locals, RuntimeTy::Null);

            let bb_check_id = BlockId(body.blocks.len());
            let bb_drain_id = BlockId(body.blocks.len() + 1);

            let mut bb_check = BasicBlock::new(bb_check_id);
            bb_check.unwind = orig_unwind;
            bb_check.handling = orig_handling;
            bb_check.shielded = orig_shielded;
            bb_check.inline = orig_inline;
            bb_check.statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(has_local),
                    value: Rvalue::Heap {
                        op: InlineHeapOp::InPlaceMut(InPlaceMutHeapOp::HasPendingDrops),
                        args: Vec::new(),
                    },
                },
                span: None,
            });
            bb_check.terminator = Some(Terminator::Branch {
                condition: Operand::Copy(Place::Local(has_local)),
                then_block: bb_drain_id,
                else_block: orig_target,
            });

            let mut bb_drain = BasicBlock::new(bb_drain_id);
            bb_drain.unwind = orig_unwind;
            bb_drain.handling = orig_handling;
            bb_drain.shielded = true;
            bb_drain.inline = orig_inline;
            bb_drain.terminator = Some(Terminator::Call {
                has_trace: false,
                callee: Operand::Constant(Constant::Function(drain_fn_id)),
                args: Vec::new(),
                ntypeargs: 0,
                destination: Place::Local(drain_res),
                target: orig_target,
                unwind: orig_unwind,
            });

            body.blocks.push(bb_check);
            body.blocks.push(bb_drain);
            bb_check_id
        };

        // 2. Unwind-path cleanup pad:
        let bb_unwind_pad_id = build_unwind_drain_pad(body, orig_unwind, orig_inline);

        if let Some(
            Terminator::HeapCall { target, unwind, .. }
            | Terminator::CallDynamic { target, unwind, .. }
            | Terminator::Call { target, unwind, .. },
        ) = &mut body.blocks[bi].terminator
        {
            *target = new_target;
            *unwind = Some(bb_unwind_pad_id);
        }
    }

    for bi in array_store_unwind_sites {
        let orig_unwind = body.blocks[bi].unwind;
        let orig_inline = body.blocks[bi].inline;
        let bb_unwind_pad_id = build_unwind_drain_pad(body, orig_unwind, orig_inline);
        body.blocks[bi].unwind = Some(bb_unwind_pad_id);
    }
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
/// So does a call that an `inline` function (`enclosing`) makes of another one
/// of its package: `inline` functions are expanded callees first, in the order
/// of the direct calls the source writes, and this one has no place there.
/// Whether the body changed.
pub(crate) fn call_known_functions<'db>(
    interner: &mut ModuleInterner<'db>,
    enclosing: Option<FunctionLoc<'db>>,
    body: &mut MirFunctionBody,
    arity: usize,
) -> bool {
    use crate::Constant;
    let db = interner.db();
    let is_inline =
        |function| baml_compiler2_hir_ty::inline_analysis::function_is_inline(db, function);
    let expanding = enclosing.filter(|&function| is_inline(DeclRef::Source(function)));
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
            if let (Some(enclosing), DeclRef::Source(called)) = (expanding, function)
                && called.file(db).source_root(db) == enclosing.file(db).source_root(db)
                && is_inline(function)
            {
                return None;
            }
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
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                    meta: (),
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

fn optimize_body(body: &mut MirFunctionBody, arity: usize, opt: crate::OptLevel) {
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
        fold_const_bool_branches(body, arity);
        eliminate_dead_blocks(body);
        bypass_passthrough_unwind_pads(body);
        eliminate_dead_blocks(body);
        merge_passthrough_blocks(body);
        values::eliminate_dead_stores(body, arity, opt);
        propagate_copies(body, arity);
        eliminate_dead_locals(body, arity);
        merge_passthrough_blocks(body);
        if before == size(body) {
            break;
        }
    }
    reorder_blocks_rpo(body);
}

/// Forward constant propagation for non-captured `bool` locals (especially
/// compiler-generated `drop_flag`s). Folds `Terminator::Branch` whose condition
/// is proven constant along all reaching paths into `Terminator::Goto` so dead
/// drop calls and empty cleanup pads vanish before inlining and escape analysis.
fn fold_const_bool_branches(body: &mut MirFunctionBody, arity: usize) {
    use baml_bcu::mir::{Constant, IntrinsicOp, RuntimeTy, Rvalue, StatementKind};

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Lattice {
        Unreached,
        Const(bool),
        Overdefined,
    }

    impl Lattice {
        fn join(self, other: Self) -> Self {
            match (self, other) {
                (Self::Unreached, x) | (x, Self::Unreached) => x,
                (Self::Const(a), Self::Const(b)) if a == b => Self::Const(a),
                _ => Self::Overdefined,
            }
        }
    }

    struct Propagator {
        tracked_slot: Vec<Option<usize>>,
        in_state: Vec<Vec<Lattice>>,
        reached: Vec<bool>,
        worklist: VecDeque<usize>,
        in_queue: Vec<bool>,
    }

    impl Propagator {
        fn eval_bool(&self, op: &Operand, state: &[Lattice]) -> Lattice {
            match op {
                Operand::Constant(Constant::Bool(b)) => Lattice::Const(*b),
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                    self.tracked_slot[l.0].map_or(Lattice::Overdefined, |s| state[s])
                }
                _ => Lattice::Overdefined,
            }
        }

        fn apply_landing(&self, block: &baml_bcu::mir::BasicBlock, state: &mut [Lattice]) {
            if let Some(landing) = block.landing {
                for local in [landing.error_local, landing.context_local] {
                    if let Some(s) = self.tracked_slot[local.0] {
                        state[s] = Lattice::Overdefined;
                    }
                }
            }
        }

        fn transfer_stmt(&self, stmt: &baml_bcu::mir::Statement, state: &mut [Lattice]) {
            let StatementKind::Assign { destination, value } = &stmt.kind else {
                return;
            };
            match destination {
                Place::Local(dst) => {
                    if let Some(dst_slot) = self.tracked_slot[dst.0] {
                        state[dst_slot] = match value {
                            Rvalue::Use(op) => self.eval_bool(op, state),
                            _ => Lattice::Overdefined,
                        };
                    }
                }
                other => {
                    if let Some(base) = other.base_local()
                        && let Some(slot) = self.tracked_slot[base.0]
                    {
                        state[slot] = Lattice::Overdefined;
                    }
                }
            }
        }

        fn propagate(&mut self, target: usize, state: &[Lattice]) {
            let mut changed = !self.reached[target];
            self.reached[target] = true;
            let dst = &mut self.in_state[target];
            for (slot, &val) in state.iter().enumerate() {
                let joined = dst[slot].join(val);
                if joined != dst[slot] {
                    dst[slot] = joined;
                    changed = true;
                }
            }
            if changed && !self.in_queue[target] {
                self.in_queue[target] = true;
                self.worklist.push_back(target);
            }
        }
    }

    let mut tracked_slot: Vec<Option<usize>> = vec![None; body.locals.len()];
    let mut num_tracked = 0usize;
    for (idx, decl) in body.locals.iter().enumerate() {
        if idx > arity && !decl.is_captured && matches!(decl.ty, RuntimeTy::Bool) {
            tracked_slot[idx] = Some(num_tracked);
            num_tracked += 1;
        }
    }
    if num_tracked == 0 {
        return;
    }

    let num_blocks = body.blocks.len();
    let entry = body.entry.0;
    let mut prop = Propagator {
        tracked_slot,
        in_state: vec![vec![Lattice::Unreached; num_tracked]; num_blocks],
        reached: vec![false; num_blocks],
        worklist: VecDeque::from([entry]),
        in_queue: vec![false; num_blocks],
    };
    prop.in_state[entry].fill(Lattice::Overdefined);
    prop.reached[entry] = true;
    prop.in_queue[entry] = true;

    let stmt_cannot_throw = |kind: &StatementKind| -> bool {
        match kind {
            StatementKind::Nop
            | StatementKind::Intrinsic {
                op: IntrinsicOp::BuiltinTraceHook(_),
                ..
            } => true,
            StatementKind::Assign {
                destination: Place::Local(_),
                value: Rvalue::Use(op),
            } => matches!(
                op,
                Operand::Constant(_)
                    | Operand::Copy(Place::Local(_))
                    | Operand::Move(Place::Local(_))
            ),
            _ => false,
        }
    };

    while let Some(bb_idx) = prop.worklist.pop_front() {
        prop.in_queue[bb_idx] = false;
        let block = &body.blocks[bb_idx];
        let mut state = prop.in_state[bb_idx].clone();
        prop.apply_landing(block, &mut state);

        for stmt in &block.statements {
            if let Some(unwind_bb) = block.unwind
                && !stmt_cannot_throw(&stmt.kind)
            {
                prop.propagate(unwind_bb.0, &state);
            }
            prop.transfer_stmt(stmt, &mut state);
        }

        // Propagate pre-terminator state to any unwind edge (block or terminator).
        let term_unwind = match block.terminator.as_ref() {
            Some(
                Terminator::Call { unwind, .. }
                | Terminator::CallValue { unwind, .. }
                | Terminator::CallDynamic { unwind, .. }
                | Terminator::VirtualCall { unwind, .. }
                | Terminator::Await { unwind, .. }
                | Terminator::HeapCall { unwind, .. },
            ) => *unwind,
            _ => None,
        };
        for unwind_bb in block.unwind.into_iter().chain(term_unwind) {
            prop.propagate(unwind_bb.0, &state);
        }

        let Some(term) = block.terminator.as_ref() else {
            continue;
        };
        match term {
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => match prop.eval_bool(condition, &state) {
                Lattice::Const(true) => prop.propagate(then_block.0, &state),
                Lattice::Const(false) => prop.propagate(else_block.0, &state),
                _ => {
                    let cond_slot = match condition {
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                            prop.tracked_slot[l.0]
                        }
                        _ => None,
                    };
                    let mut then_state = state.clone();
                    if let Some(s) = cond_slot {
                        then_state[s] = Lattice::Const(true);
                    }
                    prop.propagate(then_block.0, &then_state);
                    let mut else_state = state;
                    if let Some(s) = cond_slot {
                        else_state[s] = Lattice::Const(false);
                    }
                    prop.propagate(else_block.0, &else_state);
                }
            },
            Terminator::NarrowBind {
                destination,
                then_block,
                else_block,
                ..
            } => {
                prop.propagate(else_block.0, &state);
                if let Some(s) = prop.tracked_slot[destination.0] {
                    state[s] = Lattice::Overdefined;
                }
                prop.propagate(then_block.0, &state);
            }
            other => {
                if let Some(dest) = baml_bcu::mir::passes::call_destination(other)
                    && let Some(base) = dest.base_local()
                    && let Some(s) = prop.tracked_slot[base.0]
                {
                    state[s] = Lattice::Overdefined;
                }
                for succ in other.successors() {
                    prop.propagate(succ.0, &state);
                }
            }
        }
    }

    // Rewrite constant branches in reachable blocks.
    for bb_idx in 0..num_blocks {
        if !prop.reached[bb_idx]
            || !matches!(
                body.blocks[bb_idx].terminator,
                Some(Terminator::Branch { .. })
            )
        {
            continue;
        }
        let mut state = prop.in_state[bb_idx].clone();
        prop.apply_landing(&body.blocks[bb_idx], &mut state);
        for stmt in &body.blocks[bb_idx].statements {
            prop.transfer_stmt(stmt, &mut state);
        }
        if let Some(Terminator::Branch {
            condition,
            then_block,
            else_block,
        }) = &body.blocks[bb_idx].terminator
        {
            match prop.eval_bool(condition, &state) {
                Lattice::Const(true) => {
                    let target = *then_block;
                    body.blocks[bb_idx].terminator = Some(Terminator::Goto { target });
                }
                Lattice::Const(false) => {
                    let target = *else_block;
                    body.blocks[bb_idx].terminator = Some(Terminator::Goto { target });
                }
                _ => {}
            }
        }
    }
}

/// Bypass cleanup landing pads that folded down to an empty `Rethrow(err, ctx)`
/// (containing only `Nop` statements and zero calls or allocations),
/// redirecting incoming `unwind` edges to the pad's outer `unwind` target so dead
/// pads vanish and tiny generic helpers remain inlineable.
fn bypass_passthrough_unwind_pads(body: &mut MirFunctionBody) {
    use baml_bcu::mir::StatementKind;

    let is_local_op = |op: &Operand, local: Local| -> bool {
        matches!(
            op,
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == local
        )
    };
    let is_noop_stmt = |kind: &StatementKind| -> bool { matches!(kind, StatementKind::Nop) };

    let mut passthrough: Vec<Option<Option<BlockId>>> = vec![None; body.blocks.len()];
    for (idx, block) in body.blocks.iter().enumerate() {
        let Some(landing) = block.landing else {
            continue;
        };
        if block.unwind == Some(block.id) {
            continue;
        }
        // Follow any pure-noop Goto chain inside this handler pad to see if it
        // immediately rethrows the landed error/context with no side effects.
        let mut cur = idx;
        let mut hops = 0usize;
        let mut is_pure_rethrow = false;
        while hops < body.blocks.len() {
            let cur_block = &body.blocks[cur];
            if !cur_block.statements.iter().all(|s| is_noop_stmt(&s.kind)) {
                break;
            }
            match &cur_block.terminator {
                Some(Terminator::Rethrow { value, context })
                    if is_local_op(value, landing.error_local)
                        && is_local_op(context, landing.context_local) =>
                {
                    is_pure_rethrow = true;
                    break;
                }
                Some(Terminator::Goto { target })
                    if body.blocks[target.0].landing.is_none()
                        && body.blocks[target.0].unwind == block.unwind =>
                {
                    cur = target.0;
                    hops += 1;
                }
                _ => break,
            }
        }
        if is_pure_rethrow {
            passthrough[idx] = Some(block.unwind);
        }
    }

    if passthrough.iter().all(Option::is_none) {
        return;
    }

    // Do not bypass a handler if another non-self block references it via `handling`
    // unless that block is itself inside the passthrough chain (dead once bypassed).
    for block in &body.blocks {
        if let Some(h) = block.handling
            && h != block.id
            && passthrough[h.0].is_some()
        {
            // Check whether `block` is only a noop continuation block of `h`.
            let is_noop_cont = block.statements.iter().all(|s| is_noop_stmt(&s.kind))
                && matches!(
                    &block.terminator,
                    Some(Terminator::Rethrow { .. } | Terminator::Goto { .. })
                );
            if !is_noop_cont {
                passthrough[h.0] = None;
            }
        }
    }

    let resolve = |mut target: Option<BlockId>| -> Option<BlockId> {
        let mut hops = 0usize;
        while let Some(bb) = target {
            if hops >= passthrough.len() {
                break;
            }
            if let Some(next) = passthrough[bb.0] {
                target = next;
                hops += 1;
            } else {
                break;
            }
        }
        target
    };

    for block in &mut body.blocks {
        block.unwind = resolve(block.unwind);
        if let Some(
            Terminator::Call { unwind, .. }
            | Terminator::CallValue { unwind, .. }
            | Terminator::CallDynamic { unwind, .. }
            | Terminator::VirtualCall { unwind, .. }
            | Terminator::Await { unwind, .. }
            | Terminator::HeapCall { unwind, .. },
        ) = &mut block.terminator
        {
            *unwind = resolve(*unwind);
        }
    }
}

/// Reports each whole place, with how it is used, and each local mentioned
/// outside a place. The locals inside a place are left to `place`.
struct Uses<P, L> {
    place: P,
    local: L,
}

impl<P: FnMut(&Place, PlaceUse), L: FnMut(Local)> MirVisitor<'_> for Uses<P, L> {
    fn visit_place(&mut self, place: &Place, use_: PlaceUse) -> ControlFlow<Infallible> {
        (self.place)(place, use_);
        ControlFlow::Continue(())
    }

    fn visit_local(&mut self, local: &Local, _use: LocalUse) -> ControlFlow<Infallible> {
        (self.local)(*local);
        ControlFlow::Continue(())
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

    // The visitor matches every statement and terminator exhaustively, so a new
    // kind cannot skip this check: it is the one cheap tripwire for a
    // reference to a retired local.
    for block in &body.blocks {
        let blk = format!("{:?}", block.id);
        let mut uses = Uses {
            place: |place: &Place, _| check_place(place, &blk),
            local: |local| check_local(local, &blk),
        };
        for stmt in &block.statements {
            let ControlFlow::Continue(()) = uses.visit_statement_kind(&stmt.kind);
        }
    }

    for block in &body.blocks {
        let blk = format!("{:?}", block.id);
        let mut uses = Uses {
            place: |place: &Place, _| check_place(place, &blk),
            local: |local| check_local(local, &blk),
        };
        if let Some(term) = &block.terminator {
            let ControlFlow::Continue(()) = uses.visit_terminator(term);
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
        let declared =
            &baml_compiler2_hir_ty::callable::callable_signature(db, function).return_type;
        DeclRuntimeTy::try_from(declared).is_ok_and(|declared| excludes_null(&declared))
    });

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
            .and_then(baml_bcu::mir::passes::call_destination);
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
/// A copy in a block that `inline` expansion copied in is not judged: the callee's type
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
            let Ok(wanted) = DeclRuntimeTy::try_from(&param.ty) else {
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
            | Terminator::CallDynamic {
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
            Terminator::Phase(never) => match *never {},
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
        | crate::StatementKind::Intrinsic { .. }
        | crate::StatementKind::VirtualFieldStore { .. }
        | crate::StatementKind::StoreGlobal { .. }
        | crate::StatementKind::Nop => {}
        crate::StatementKind::Phase(never) => match *never {},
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
                        crate::Rvalue::Heap {
                            op: crate::InlineHeapOp::Alloc(crate::AllocHeapOp::SlotRefNewCell),
                            args,
                        } => {
                            for arg in args {
                                match arg {
                                    Operand::Copy(Place::Local(local))
                                    | Operand::Move(Place::Local(local)) => check!(
                                        state.celled[local.0],
                                        "slot_ref_new_cell takes {local} in {block_id:?} of {name} before its cell exists"
                                    ),
                                    Operand::Copy(Place::Capture(_))
                                    | Operand::Move(Place::Capture(_)) => {}
                                    Operand::Copy(_) | Operand::Move(_) | Operand::Constant(_) => {
                                        check!(
                                            false,
                                            "slot_ref_new_cell operand {arg:?} in {block_id:?} of {name} is not a cell pointer"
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
                kind @ (crate::StatementKind::Intrinsic { .. }
                | crate::StatementKind::VirtualFieldStore { .. }
                | crate::StatementKind::StoreGlobal { .. }
                | crate::StatementKind::Nop) => {
                    let ControlFlow::Continue(()) = Uses {
                        place: |place: &Place, _| read_place(&state, place),
                        local: |_| {},
                    }
                    .visit_statement_kind(kind);
                }
                crate::StatementKind::Phase(never) => match *never {},
            }
            transfer(&mut state, &stmt.kind);
        }

        match &block.terminator {
            Some(Terminator::Return) => read_local(&state, Local(0), "return of"),
            // The local a `NarrowBind` binds is written, not read.
            Some(terminator) => {
                let ControlFlow::Continue(()) = Uses {
                    place: |place: &Place, use_| match use_ {
                        PlaceUse::Write => write_place(&state, place),
                        PlaceUse::Copy | PlaceUse::Move | PlaceUse::Read => {
                            read_place(&state, place);
                        }
                    },
                    local: |_| {},
                }
                .visit_terminator(terminator);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BasicBlock, BinOp, Constant, LocalDecl, OperandKind, OptLevel, RuntimeTy, Rvalue,
        Statement, StatementKind,
    };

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
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
                meta: (),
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
    mut x: int
}

type InnerAlias = Inner

class Outer {
    mut inner: InnerAlias
}

function read_nested(o: Outer) -> int {
    o.inner.x
}

function write_nested(mut o: Outer) -> int {
    o.inner.x = 42;
    o.inner.x
}

function scalar_replaced_alias() -> int {
    own o = Outer { inner: Inner { x: 1 } };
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

        for opt in [crate::OptLevel::Zero, crate::OptLevel::One] {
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

    #[test]
    fn dead_stores_preserve_named_definitions_at_o0_but_optimize_temporaries() {
        let mut block = BasicBlock::new(BlockId(0));
        for (local, value) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
            block.statements.push(Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(local)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(value))),
                },
                span: None,
            });
        }
        block.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::copy_local(Local(1)),
                    right: Operand::copy_local(Local(2)),
                },
            },
            span: None,
        });
        block.terminator = Some(Terminator::Return);
        let original = MirFunctionBody {
            blocks: vec![block],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: [None, Some("named"), None]
                .into_iter()
                .map(|name| LocalDecl {
                    name: name.map(baml_base::Name::new),
                    ty: RuntimeTy::int(),
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                    meta: (),
                })
                .collect(),
        };
        for opt in [OptLevel::Zero, OptLevel::One] {
            let mut body = original.clone();
            values::eliminate_dead_stores(&mut body, 0, opt);
            let defs = count_local_defs(&body);
            assert_eq!(
                defs[1],
                if opt == OptLevel::Zero { 2 } else { 1 },
                "{opt:?}"
            );
            assert_eq!(defs[2], 1, "unnamed temporary at {opt:?}");
            if opt == OptLevel::Zero {
                optimize_body(&mut body, 0, opt);
                let named = body
                    .locals
                    .iter()
                    .position(|local| local.name.is_some())
                    .unwrap();
                assert_eq!(count_local_defs(&body)[named], 2);
            }
        }
    }
}

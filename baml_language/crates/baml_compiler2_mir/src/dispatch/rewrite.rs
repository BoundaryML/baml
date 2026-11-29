//! The dispatch rewrite: [`super::decide`] applied at every dispatch of a
//! body.

use baml_compiler2_hir::loc::FunctionLoc;
use baml_compiler2_hir_ty::extern_loc::FunctionRef;
use baml_type::{DeclName, ParamTy, Ty};

use super::decide::{Arm, Decision, Resolved, decide_dispatch, decide_type_keyed, frame_params};
use crate::{
    BasicBlock, BlockId, Constant, Local, LocalDecl, MirFunctionBody, Operand, Place,
    RuntimeLowering, RuntimeTy, Rvalue, Statement, StatementKind, Terminator, TyTemplate, TypeTest,
    optimize::contract,
};

/// The value arguments of a call laid out as `layout` (positional when
/// `None`), placed in `func`'s own layout ([`crate::function_layout`]): what
/// a direct call to `func` passes. A defaulted parameter the call does not
/// supply, such as one an implementation declares beyond its interface's
/// method, is passed `<omitted>`. A traced call's trailing trace attachment
/// stays last. The one place a call whose callee is known is padded.
pub(crate) fn arguments_for_callee<'db>(
    db: &'db dyn crate::Db,
    func: FunctionRef<'db>,
    values: &[Operand<'db>],
    layout: Option<&baml_type::CallLayout>,
    has_trace: bool,
) -> Vec<Operand<'db>> {
    let native = crate::function_layout(db, func);
    let (values, trace) = if has_trace {
        let (trace, values) = values
            .split_last()
            .unwrap_or_else(|| unreachable!("a traced call carries its trace attachment"));
        (values, Some(trace))
    } else {
        (values, None)
    };
    let positional = baml_type::CallLayout::positional(values.len());
    let slots = layout
        .unwrap_or(&positional)
        .map_to(&native)
        .unwrap_or_else(|mismatch| {
            unreachable!(
                "a call does not fit `{}`: {mismatch}",
                crate::function_display_name(db, func)
            )
        });
    let mut arguments: Vec<Operand<'db>> = slots
        .into_iter()
        .map(|slot| match slot {
            Some(index) => values[index].clone(),
            None => Operand::Constant(Constant::OmittedArg),
        })
        .collect();
    arguments.extend(trace.cloned());
    arguments
}

/// What a rewrite reads a body's types in: the frame its type variables are
/// slots of, and its package's aliases.
pub(crate) struct Frame<'a> {
    runtime: RuntimeLowering<'a>,
    params: Vec<ParamTy>,
}

impl<'a> Frame<'a> {
    /// The frame of the function `root` (a lambda's is its enclosing
    /// function's), or of a global initializer when `None`, for a body
    /// written in `file`, whose package's aliases it reads.
    pub(crate) fn of(
        db: &'a dyn crate::Db,
        root: Option<FunctionLoc<'a>>,
        file: baml_base::SourceFile,
    ) -> Self {
        Frame {
            runtime: RuntimeLowering::of(db, file.source_root(db)),
            params: frame_params(db, root),
        }
    }

    pub(crate) fn params(&self) -> &[ParamTy] {
        &self.params
    }

    pub(crate) fn template(&self, ty: &Ty<DeclName>) -> TyTemplate {
        crate::tir2_to_template(ty, &self.runtime, &self.params)
    }
}

/// Apply [`decide`] at every dispatch of `body`. Whether anything changed.
pub(crate) fn resolve_dispatches<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
) -> bool {
    let mut changed = false;
    let mut block = 0;
    while block < body.blocks.len() {
        changed |= resolve_block(db, frame, body, BlockId(block));
        block += 1;
    }
    changed
}

/// Apply [`decide`] at the dispatches of one block. A union's arms are new
/// blocks appended to the body, and a statement's continuation moves to one,
/// so a caller walking the blocks by index reaches the rest. Whether the
/// block changed.
pub(crate) fn resolve_block<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
    block: BlockId,
) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index < body.blocks[block.0].statements.len() {
        changed |= resolve_statement(db, frame, body, block, index);
        index += 1;
    }
    resolve_terminator(db, frame, body, block) || changed
}

fn resolve_terminator<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
    block: BlockId,
) -> bool {
    let Some(call) = body.blocks[block.0].terminator.clone() else {
        return false;
    };
    let Terminator::VirtualCall {
        iface,
        method,
        args,
        ntypeargs,
        self_arg,
        ..
    } = &call
    else {
        return false;
    };
    let receiver = &args[ntypeargs + self_arg];
    let Some((receiver_ty, decision)) =
        decide_dispatch(db, &frame.params, body, receiver, iface, method)
    else {
        return false;
    };
    match decision {
        Decision::Stays => false,
        Decision::Direct(resolved) => {
            let direct = direct_call(db, frame, body, block, &resolved, &call, receiver.clone());
            body.blocks[block.0].terminator = Some(direct);
            true
        }
        Decision::Split(arms) => {
            let tests = arm_tests(db, frame, &arms);
            let receiver = receiver_local(db, body, block, receiver, receiver_ty);
            split(
                db,
                frame,
                body,
                block,
                receiver,
                &arms,
                tests,
                &mut |body, at, decision, narrowed, _| {
                    let receiver = Operand::Copy(Place::Local(narrowed));
                    let terminator = match decision {
                        Decision::Direct(resolved) => {
                            direct_call(db, frame, body, at, resolved, &call, receiver)
                        }
                        _ => with_receiver(&call, receiver),
                    };
                    body.blocks[at.0].terminator = Some(terminator);
                },
            );
            true
        }
    }
}

fn resolve_statement<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
    block: BlockId,
    index: usize,
) -> bool {
    let StatementKind::Assign { destination, value } =
        body.blocks[block.0].statements[index].kind.clone()
    else {
        return false;
    };
    match value {
        Rvalue::MakeVirtualBoundMethod {
            iface,
            method,
            receiver,
            type_args,
        } => {
            let Some((receiver_ty, decision)) =
                decide_dispatch(db, &frame.params, body, &receiver, &iface, &method)
            else {
                return false;
            };
            // The value one arm binds, on `receiver` declared `receiver_ty`.
            let bound = |decision: &Decision<'db>,
                         receiver: Operand<'db>,
                         receiver_ty: &RuntimeTy| match decision {
                Decision::Direct(resolved) => crate::lower::bound_method(
                    resolved.func,
                    receiver,
                    Some(receiver_ty),
                    |ty| frame.template(ty),
                    resolved
                        .frame
                        .iter()
                        .map(|ty| frame.template(ty))
                        .chain(type_args.iter().cloned())
                        .collect(),
                ),
                _ => Rvalue::MakeVirtualBoundMethod {
                    iface: iface.clone(),
                    method: method.clone(),
                    receiver,
                    type_args: type_args.clone(),
                },
            };
            match &decision {
                Decision::Stays => false,
                Decision::Direct(_) => {
                    let value = bound(&decision, receiver, &receiver_ty);
                    set_value(body, block, index, value);
                    true
                }
                Decision::Split(arms) => {
                    let tests = arm_tests(db, frame, arms);
                    let continuation = split_block_after(body, block, index);
                    let receiver = receiver_local(db, body, block, &receiver, receiver_ty);
                    split(
                        db,
                        frame,
                        body,
                        block,
                        receiver,
                        arms,
                        tests,
                        &mut |body, at, decision, narrowed, narrowed_ty| {
                            let receiver = Operand::Copy(Place::Local(narrowed));
                            let value = bound(decision, receiver, narrowed_ty);
                            assign(body, at, destination.clone(), value);
                            body.blocks[at.0].terminator = Some(Terminator::Goto {
                                target: continuation,
                            });
                        },
                    );
                    true
                }
            }
        }
        Rvalue::MakeVirtualFunction {
            self_ty,
            iface,
            method,
            type_args,
        } => match decide_type_keyed(db, &frame.params, &self_ty, &iface, &method) {
            Decision::Stays => false,
            // Lowering names a type-keyed reference whose `Self` decides it,
            // own type arguments included, and the inliner copies none whose
            // `Self` it would decide while those are operands.
            Decision::Direct(resolved) => {
                assert!(
                    type_args.is_empty(),
                    "internal compiler error: the type-keyed reference to {method} is \
                     decided but holds its own type arguments as operands"
                );
                let templates = resolved.frame.iter().map(|ty| frame.template(ty)).collect();
                set_value(
                    body,
                    block,
                    index,
                    crate::lower::resolved_function_value(resolved.func, templates),
                );
                true
            }
            Decision::Split(_) => {
                unreachable!("a type-keyed reference is never split; see `decide_type_keyed`")
            }
        },
        _ => false,
    }
}

/// The direct call `call`, a `virtual_call`, becomes on `receiver` once
/// `resolved` names its function, emitted at the end of `at`: the callee's
/// owner frame loaded there, then the call's own type arguments, then its
/// value arguments in the callee's parameter order.
pub(crate) fn direct_call<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
    at: BlockId,
    resolved: &Resolved<'db>,
    call: &Terminator<'db>,
    receiver: Operand<'db>,
) -> Terminator<'db> {
    let Terminator::VirtualCall {
        has_trace,
        layout,
        args,
        ntypeargs,
        self_arg,
        destination,
        target,
        unwind,
        ..
    } = with_receiver(call, receiver)
    else {
        unreachable!("only a `virtual_call` becomes a direct call")
    };
    let mut type_args: Vec<Operand<'db>> = resolved
        .frame
        .iter()
        .map(|ty| {
            let local = push_local(db, body, RuntimeTy::type_type());
            assign(
                body,
                at,
                Place::Local(local),
                Rvalue::LoadType {
                    template: frame.template(ty),
                    scoped_ty: None,
                },
            );
            Operand::Copy(Place::Local(local))
        })
        .collect();
    type_args.extend(args[..ntypeargs].iter().cloned());
    let values = arguments_for_callee(
        db,
        resolved.func,
        &args[ntypeargs..],
        Some(&layout),
        has_trace,
    );
    debug_assert!(self_arg < values.len(), "the receiver is a value argument");
    let callee = Operand::Constant(Constant::Function(resolved.func));
    let (args, ntypeargs) = crate::signature::direct_call_operands(db, &callee, type_args, values);
    // The function named may return `never` where the interface's method
    // does not.
    let (destination, target) =
        never_continuation(db, body, at, resolved.func, destination, target);
    Terminator::Call {
        has_trace,
        callee,
        args,
        ntypeargs,
        destination,
        target,
        unwind,
    }
}

/// Where a direct call of `function` from the block `at` writes and
/// continues, given where the call it replaces did. A function declared to
/// return `never` writes a `never` local and continues nowhere, whatever the
/// replaced call's callee type said: a new local and an `unreachable` block.
/// Any other call keeps `destination` and `target`.
pub(crate) fn never_continuation(
    db: &dyn crate::Db,
    body: &mut MirFunctionBody<'_>,
    at: BlockId,
    function: FunctionRef<'_>,
    destination: Place,
    target: BlockId,
) -> (Place, BlockId) {
    if !returns_never(db, function)
        || matches!(&destination, Place::Local(local) if matches!(body.locals[local.0].ty, RuntimeTy::Never))
    {
        return (destination, target);
    }
    let dead = push_block_like(body, at);
    body.blocks[dead.0].terminator = Some(Terminator::Unreachable);
    (Place::Local(push_local(db, body, RuntimeTy::Never)), dead)
}

/// Whether `function` is declared to return `never`, once the aliases of
/// its return type are expanded as lowering expands them.
pub(crate) fn returns_never(db: &dyn crate::Db, function: FunctionRef<'_>) -> bool {
    let ty = &baml_compiler2_hir_ty::callable::callable_signature(db, function).return_type;
    match ty {
        baml_type::Ty::Never => true,
        baml_type::Ty::TypeAlias(head) => matches!(
            crate::RuntimeLowering::of(db, head.root()).convert(ty),
            RuntimeTy::Never
        ),
        _ => false,
    }
}

/// `call`, a `virtual_call`, dispatching on `receiver` instead.
fn with_receiver<'db>(call: &Terminator<'db>, receiver: Operand<'db>) -> Terminator<'db> {
    let mut call = call.clone();
    let Terminator::VirtualCall {
        args,
        ntypeargs,
        self_arg,
        ..
    } = &mut call
    else {
        unreachable!("only a `virtual_call` has a receiver")
    };
    args[*ntypeargs + *self_arg] = receiver;
    call
}

/// The test of each arm but the last, worked out before the body changes:
/// what a `match` arm `let v: Member` tests ([`crate::lower::arm_test_template`]).
fn arm_tests<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    arms: &[Arm<'_>],
) -> Vec<TypeTest<'db>> {
    arms[..arms.len() - 1]
        .iter()
        .map(|arm| {
            crate::lower::arm_test_template(&arm.member, &frame.runtime, &frame.params)
                .and_then(|template| crate::lower::type_test_of(db, template))
                .unwrap_or_else(|| {
                    panic!(
                        "internal compiler error: a union member `{:?}` the dispatch decides \
                         has no run-time test",
                        arm.member
                    )
                })
        })
        .collect()
}

/// The local `receiver` is, or a new one declared `ty` holding it, copied at
/// the end of `block`.
fn receiver_local<'db>(
    db: &dyn crate::Db,
    body: &mut MirFunctionBody<'db>,
    block: BlockId,
    receiver: &Operand<'db>,
    ty: RuntimeTy,
) -> Local {
    if let Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) = receiver {
        return *local;
    }
    let local = push_local(db, body, ty);
    assign(
        body,
        block,
        Place::Local(local),
        Rvalue::Use(receiver.clone()),
    );
    local
}

/// Make `block` end in the per-member test of `receiver` and give each arm a
/// block: `arm(body, arm_block, decision, narrowed, narrowed_ty)` fills it,
/// where `narrowed` holds the value as the arm's member. `tests` are the
/// tests of every arm but the last ([`arm_tests`]); the last arm takes what
/// is left.
#[expect(clippy::too_many_arguments)]
fn split<'db>(
    db: &'db dyn crate::Db,
    frame: &Frame<'_>,
    body: &mut MirFunctionBody<'db>,
    block: BlockId,
    receiver: Local,
    arms: &[Arm<'db>],
    tests: Vec<TypeTest<'db>>,
    arm: &mut dyn FnMut(&mut MirFunctionBody<'db>, BlockId, &Decision<'db>, Local, &RuntimeTy),
) {
    let union_ty = body.local(receiver).ty.clone();
    let mut current = block;
    let mut tests = tests.into_iter();
    for member in arms {
        let arm_block = push_block_like(body, block);
        let source = match tests.next() {
            Some(test) => {
                let next = push_block_like(body, block);
                let snapshot = push_local(db, body, union_ty.clone());
                assign(
                    body,
                    current,
                    Place::Local(snapshot),
                    Rvalue::Use(Operand::Copy(Place::Local(receiver))),
                );
                body.blocks[current.0].terminator = Some(Terminator::NarrowBind {
                    source: Operand::Copy(Place::Local(snapshot)),
                    test,
                    destination: snapshot,
                    then_block: arm_block,
                    else_block: next,
                });
                current = next;
                snapshot
            }
            None => {
                body.blocks[current.0].terminator = Some(Terminator::Goto { target: arm_block });
                receiver
            }
        };
        let narrowed_ty = crate::canonical_ty(db, frame.runtime.convert(&member.member));
        // The arm's test, or the arms before it, have shown the value is of
        // the member's type; when the member is not a subtype of the union
        // (a literal's primitive), through the union's members it covers.
        let source_ty = body.local(source).ty.clone();
        let facts = baml_compiler2_hir_ty::facts::Facts::new(db);
        let source = match contract::meet(db, &facts, &source_ty, &narrowed_ty) {
            Some(meet) => {
                let covered = push_local(db, body, meet);
                let value = Operand::Copy(Place::Local(source));
                assign(
                    body,
                    arm_block,
                    Place::Local(covered),
                    Rvalue::Narrow(value),
                );
                covered
            }
            None => source,
        };
        let narrowed = push_local(db, body, narrowed_ty.clone());
        let value = Operand::Copy(Place::Local(source));
        let from = body.local(source).ty.clone();
        let value = contract::type_change(db, &facts, value, &from, &narrowed_ty);
        assign(body, arm_block, Place::Local(narrowed), value);
        arm(body, arm_block, &member.decision, narrowed, &narrowed_ty);
    }
}

fn push_local(db: &dyn crate::Db, body: &mut MirFunctionBody<'_>, ty: RuntimeTy) -> Local {
    let local = Local(body.locals.len());
    body.locals.push(LocalDecl {
        name: None,
        ty: crate::canonical_ty(db, ty),
        span: None,
        scope_span: None,
        is_captured: false,
        maybe_omitted: false,
        checked_unknown: false,
    });
    local
}

/// A new block under the same handler, shielding and inline scope as `like`.
fn push_block_like(body: &mut MirFunctionBody<'_>, like: BlockId) -> BlockId {
    let id = BlockId(body.blocks.len());
    let model = &body.blocks[like.0];
    let mut block = BasicBlock::new(id);
    block.span = model.span;
    block.terminator_span = model.terminator_span;
    block.unwind = model.unwind;
    block.handling = model.handling;
    block.shielded = model.shielded;
    block.inline.clone_from(&model.inline);
    body.blocks.push(block);
    id
}

fn assign<'db>(body: &mut MirFunctionBody<'db>, block: BlockId, place: Place, value: Rvalue<'db>) {
    body.blocks[block.0].statements.push(Statement {
        kind: StatementKind::Assign {
            destination: place,
            value,
        },
        span: None,
    });
}

fn set_value<'db>(body: &mut MirFunctionBody<'db>, block: BlockId, index: usize, new: Rvalue<'db>) {
    if let StatementKind::Assign { value, .. } = &mut body.blocks[block.0].statements[index].kind {
        *value = new;
    }
}

/// Move what follows statement `index` of `block`, its terminator included,
/// to a new block, and drop the statement itself; `block` is left without a
/// terminator. The new block.
fn split_block_after(body: &mut MirFunctionBody<'_>, block: BlockId, index: usize) -> BlockId {
    let continuation = push_block_like(body, block);
    let rest = body.blocks[block.0].statements.split_off(index + 1);
    body.blocks[block.0].statements.truncate(index);
    let terminator = body.blocks[block.0].terminator.take();
    body.blocks[continuation.0].statements = rest;
    body.blocks[continuation.0].terminator = terminator;
    continuation
}

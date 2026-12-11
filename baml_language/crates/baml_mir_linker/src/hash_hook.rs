//! Recognizes `baml.ops.Equals.hash` bodies that only hash fields of `self`.

use baml_bcu::mir::{
    CallHeapOp, Constant, FallibleHeapOp, Local, MirFunction, MirFunctionKind, Operand, Place,
    Rvalue, StatementKind, Terminator,
};

/// What a local of the hook body holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Receiver,
    Hasher,
    ReceiverField(usize),
    Other,
}

/// The fields of `self`, in order, that the hash hook `hook` feeds to
/// `_hash_structural_default` with its `state` argument, when that is all the
/// body does: it reads those fields, makes those calls, and returns `null`.
/// `field_is_scalar(i)` must hold for each field read. `None` for any other
/// body.
///
/// For such a hook, `hook(x, state)` writes the same bytes to `state` as
/// `_hash_structural_default` does for each listed field of `x` in turn, and
/// nothing else.
pub fn hash_hook_fields(
    hook: &MirFunction,
    field_is_scalar: impl Fn(usize) -> bool,
) -> Option<Vec<u32>> {
    let MirFunctionKind::Bytecode(body) = &hook.kind else {
        return None;
    };
    if hook.arity != 2 || !hook.lambdas.is_empty() {
        return None;
    }
    let mut held = vec![Held::Other; body.locals.len()];
    *held.get_mut(1)? = Held::Receiver;
    *held.get_mut(2)? = Held::Hasher;
    let read = |held: &[Held], op: &Operand| -> Held {
        match op {
            Operand::Copy(place) | Operand::Move(place) => match place {
                Place::Local(Local(l)) => held.get(*l).copied().unwrap_or(Held::Other),
                Place::Field { base, field } => match **base {
                    Place::Local(Local(l)) if held.get(l) == Some(&Held::Receiver) => {
                        Held::ReceiverField(*field)
                    }
                    _ => Held::Other,
                },
                _ => Held::Other,
            },
            Operand::Constant(_) => Held::Other,
        }
    };

    let mut fields = Vec::new();
    let mut returns_null = false;
    let mut block = body.entry;
    for _ in 0..body.blocks.len() {
        let bb = body.blocks.get(block.0)?;
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Nop => {}
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Null)),
                } => returns_null = true,
                StatementKind::Assign {
                    destination: Place::Local(Local(dst)),
                    value: Rvalue::Use(op) | Rvalue::Widen(op),
                } if *dst != 0 => {
                    let h = read(&held, op);
                    if h == Held::Other {
                        return None;
                    }
                    *held.get_mut(*dst)? = h;
                }
                _ => return None,
            }
        }
        match bb.terminator.as_ref()? {
            Terminator::Goto { target } => block = *target,
            Terminator::HeapCall {
                op: CallHeapOp::Fallible(FallibleHeapOp::HashStructuralDefault),
                type_args,
                args,
                destination: Place::Local(Local(dst)),
                target,
                ..
            } if type_args.is_empty() && args.len() == 2 && *dst != 0 => {
                let Held::ReceiverField(f) = read(&held, &args[0]) else {
                    return None;
                };
                if read(&held, &args[1]) != Held::Hasher || !field_is_scalar(f) {
                    return None;
                }
                *held.get_mut(*dst)? = Held::Other;
                fields.push(u32::try_from(f).ok()?);
                block = *target;
            }
            Terminator::Return => return returns_null.then_some(fields),
            _ => return None,
        }
    }
    None
}

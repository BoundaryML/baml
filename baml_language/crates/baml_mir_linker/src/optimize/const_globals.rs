//! Replaces reads of globals whose initializer is a scalar literal with the
//! literal itself.
//!
//! A global is written exactly once: the package initializer calls each
//! global's initializer function in dependency order and stores the result,
//! before `main` runs, and no other MIR stores to a global. When that
//! initializer only returns an `int`, `float` or `bool` literal, every read
//! after the store yields the literal, so the read can be the constant and the
//! backends can use it as an immediate and fold it. (A read before the store
//! can only come from an earlier global's initializer and would see an unset
//! slot; it sees the literal instead.)

use baml_bcu::{
    FuncKey,
    mir::{
        BlockId, Constant, Local, MirFunction, MirFunctionBody, MirFunctionKind, Operand, Place,
        Rvalue, StatementKind, Terminator,
    },
};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::types::PackageIdx;

pub(super) fn fold_scalar_globals(
    global_count: usize,
    funcs: &mut [(PackageIdx, baml_bcu::LocalFunc)],
) {
    let mut values: Vec<Option<Constant>> = vec![None; global_count];
    for (_, lf) in funcs.iter() {
        if let FuncKey::GlobalInit(global) = lf.key
            && let MirFunctionKind::Bytecode(body) = &lf.body.kind
            && let Some(slot) = values.get_mut(global.as_usize())
        {
            *slot = returned_literal(body);
        }
    }
    if values.iter().all(Option::is_none) {
        return;
    }
    funcs.par_iter_mut().for_each(|(_, lf)| {
        if !matches!(lf.key, FuncKey::PackageInit | FuncKey::GlobalInit(_)) {
            fold_in_function(&values, &mut lf.body);
        }
    });
}

/// The `int`, `float` or `bool` literal `body` returns when it is straight-line
/// code that only assigns literals and copies between locals.
fn returned_literal(body: &MirFunctionBody) -> Option<Constant> {
    let mut known: FxHashMap<Local, Constant> = FxHashMap::default();
    let mut block = BlockId(0);
    for _ in 0..body.blocks.len() {
        let bb = body.blocks.get(block.0)?;
        for stmt in &bb.statements {
            let StatementKind::Assign {
                destination: Place::Local(dest),
                value: Rvalue::Use(op),
            } = &stmt.kind
            else {
                return None;
            };
            let value = match op {
                Operand::Constant(
                    c @ (Constant::Int(_) | Constant::Float(_) | Constant::Bool(_)),
                ) => c.clone(),
                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => {
                    known.get(src)?.clone()
                }
                _ => return None,
            };
            known.insert(*dest, value);
        }
        match bb.terminator.as_ref()? {
            Terminator::Goto { target } => block = *target,
            Terminator::Return => return known.get(&Local(0)).cloned(),
            _ => return None,
        }
    }
    None
}

fn fold_in_function(values: &[Option<Constant>], func: &mut MirFunction) {
    if let MirFunctionKind::Bytecode(body) = &mut func.kind {
        let mut fold = |op: &mut Operand| {
            if let Operand::Constant(Constant::GlobalItem(global)) = op
                && let Some(Some(value)) = values.get(global.as_usize())
            {
                *op = Operand::Constant(value.clone());
            }
        };
        for bb in &mut body.blocks {
            for stmt in &mut bb.statements {
                if let StatementKind::Assign { value, .. } = &mut stmt.kind {
                    match value {
                        Rvalue::Use(op)
                        | Rvalue::Narrow(op)
                        | Rvalue::Widen(op)
                        | Rvalue::UnaryOp { operand: op, .. }
                        | Rvalue::Convert { operand: op, .. } => fold(op),
                        Rvalue::BinaryOp { left, right, .. } => {
                            fold(left);
                            fold(right);
                        }
                        Rvalue::Array(_, elems) | Rvalue::Aggregate { fields: elems, .. } => {
                            elems.iter_mut().for_each(&mut fold);
                        }
                        _ => {}
                    }
                }
            }
            match &mut bb.terminator {
                Some(Terminator::Branch { condition, .. }) => fold(condition),
                Some(
                    Terminator::Call { args, .. }
                    | Terminator::CallValue { args, .. }
                    | Terminator::VirtualCall { args, .. },
                ) => args.iter_mut().for_each(&mut fold),
                _ => {}
            }
        }
    }
    for lambda in &mut func.lambdas {
        fold_in_function(values, lambda);
    }
}

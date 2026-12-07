//! The boundary manifest of `baml pack --native --shared`: facts about the
//! exported functions that the run-time export table does not carry,
//! computed from the linked MIR (see `bex2_boundary/src/manifest.rs` for
//! the format). Owned with the type model (phase 1 track A); the linker
//! side is `native_shared.rs`.

use std::collections::HashMap;

use baml_bcu::{
    FuncId,
    mir::{Constant, MirFunctionKind, Operand, Terminator},
};
use baml_mir_linker::LinkedMirProgram;

/// Which functions can wait (sleep, await, spawn, do I/O, call a function
/// value or a Rust `async` function), transitively over direct calls.
/// Conservative: an interface call or a function value counts as waiting.
pub(crate) fn may_wait(linked: &LinkedMirProgram, count: usize) -> Vec<bool> {
    let mut waits = vec![false; count];
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (raw, wait) in waits.iter_mut().enumerate() {
        let (_, lf) = linked.func(FuncId::new(raw as u32));
        let mir = &lf.body;
        let direct = match &mir.kind {
            MirFunctionKind::Builtin { kind, rust, .. } => {
                matches!(kind, baml_bcu::mir::BuiltinKind::Io)
                    || rust
                        .as_ref()
                        .is_some_and(|r| r.directives.has(baml_db::RustDirective::Async))
            }
            MirFunctionKind::Bytecode(body) => {
                let mut w = false;
                for bb in &body.blocks {
                    match &bb.terminator {
                        Some(
                            Terminator::Spawn { .. }
                            | Terminator::Await { .. }
                            | Terminator::CallValue { .. }
                            | Terminator::VirtualCall { .. },
                        ) => w = true,
                        Some(Terminator::HeapCall { op, .. }) if op.may_suspend() => w = true,
                        Some(Terminator::Call {
                            callee: Operand::Constant(Constant::Function(callee)),
                            ..
                        }) => callers
                            .entry(callee.as_usize() as u32)
                            .or_default()
                            .push(raw as u32),
                        Some(Terminator::Call { .. }) => w = true,
                        _ => {}
                    }
                }
                w || !mir.lambdas.is_empty()
            }
        };
        *wait = direct;
    }
    let mut work: Vec<u32> = (0..count as u32).filter(|&i| waits[i as usize]).collect();
    while let Some(f) = work.pop() {
        if let Some(cs) = callers.get(&f) {
            for &c in cs {
                if !waits[c as usize] {
                    waits[c as usize] = true;
                    work.push(c);
                }
            }
        }
    }
    waits
}

/// The manifest JSON for the export list `funcs` (see `bex2_boundary::manifest`).
pub(crate) fn manifest_json(linked: &LinkedMirProgram, funcs: &[(FuncId, String)]) -> String {
    let total = linked.funcs.len();
    let waits = may_wait(linked, total);
    let functions: Vec<serde_json::Value> = funcs
        .iter()
        .map(|(fid, qualified)| {
            serde_json::json!({
                "qualified_name": qualified,
                "may_wait": waits.get(fid.as_usize()).copied().unwrap_or(true),
            })
        })
        .collect();
    serde_json::json!({"version": 1, "functions": functions}).to_string()
}

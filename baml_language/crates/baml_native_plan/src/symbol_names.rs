use baml_bcu::TypeDefId;

use crate::reach::{CompiledFuncId, HookKind};

pub fn trampoline_symbol(id: CompiledFuncId) -> String {
    format!("__baml_trampoline_{}", id.0)
}

pub fn class_hook_symbol(kind: HookKind, tid: TypeDefId) -> String {
    format!("__baml_hook_{}_{}", kind.name(), tid.raw())
}

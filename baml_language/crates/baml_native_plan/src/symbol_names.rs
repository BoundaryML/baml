//! Names of generated entry-point symbols shared by AOT backends.

use baml_bcu::TypeDefId;

use crate::reach::{CompiledFuncId, HookKind};

/// Symbol of the uniform-signature trampoline for compiled function `id`.
pub fn trampoline_symbol(id: CompiledFuncId) -> String {
    format!("__baml_trampoline_{}", id.0)
}

/// Symbol of the `kind` hook adapter for class `tid`.
pub fn class_hook_symbol(kind: HookKind, tid: TypeDefId) -> String {
    format!("__baml_hook_{}_{}", kind.name(), tid.raw())
}

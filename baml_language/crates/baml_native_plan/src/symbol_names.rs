//! Names of the symbols that backends generate for a program.
//!
//! Compiled function bodies are named by [`crate::reach`]
//! (`CompiledFuncSpec::symbol_name`, `__baml_fn_{fid}` and
//! `__baml_fn_{fid}_lam_{path}`). This module names the generated entry
//! points around them. Static data symbols the runtime looks up by name are
//! constants in `bex2_abi` (`STATIC_META_SYMBOL` and others).

use baml_bcu::TypeDefId;

use crate::reach::CompiledFuncId;

/// Kind of a generated class hook adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClassHookKind {
    FromJson,
    ToJson,
    Eq,
    Hash,
    ToString,
    Cleanup,
}

impl ClassHookKind {
    const fn name(self) -> &'static str {
        match self {
            Self::FromJson => "from_json",
            Self::ToJson => "to_json",
            Self::Eq => "eq",
            Self::Hash => "hash",
            Self::ToString => "to_string",
            Self::Cleanup => "cleanup",
        }
    }
}

/// Symbol of the uniform-signature trampoline for compiled function `id`.
pub fn trampoline_symbol(id: CompiledFuncId) -> String {
    format!("__baml_trampoline_{}", id.0)
}

/// Symbol of the `kind` hook adapter for class `tid`.
pub fn class_hook_symbol(kind: ClassHookKind, tid: TypeDefId) -> String {
    format!("__baml_hook_{}_{}", kind.name(), tid.raw())
}

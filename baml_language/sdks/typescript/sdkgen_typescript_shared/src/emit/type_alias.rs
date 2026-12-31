//! `TypeScriptTypeAlias` — shared TypeScript type alias.
//!
//! Emits `export type Foo = <RHS>`. `recursive` is consumed by
//! `group_and_sort` (recursive aliases hoist to the front of the leaf).

use baml_sdkgen_types::Ty;

pub(crate) struct TypeScriptTypeAlias {
    pub(crate) name: String,
    /// The `Ty` that this alias resolves to; fed to `translate_ty` in
    /// Phase 3.
    pub(crate) resolves_to: Ty,
    pub(crate) recursive: bool,
}

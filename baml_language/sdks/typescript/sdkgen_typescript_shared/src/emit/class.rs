//! `TypeScriptClass` — shared TypeScript class definition.
//!
//! Covers user-code classes and stdlib classes (`baml.http.Response`, …).
//! Emits `export class` (with fields and a
//! field-object constructor); the five runtime-owned stdlib types
//! (media + stream) instead re-export from the configured runtime package,
//! and a class the engine keeps for itself (`reflect.Package`, …) emits as a
//! reference with methods alone.

use baml_sdkgen_types::{ClassCrossing, Name, Ty};

use crate::emit::method::TypeScriptMethodBinding;

pub(crate) struct TypeScriptClass {
    /// TS identifier (bare name).
    pub(crate) name: String,
    /// Source pool key. The native back end looks the class up by it, and it
    /// marks the five runtime-owned stdlib types (media + stream).
    pub(crate) source: Name,
    /// `TypeVar` names declared on this class.
    pub(crate) generic_params: Vec<String>,
    /// Joined `///` doc-comment lines from the BAML class declaration.
    pub(crate) docstring: Option<String>,
    /// How an instance crosses the host boundary.
    pub(crate) crossing: ClassCrossing,
    /// Class fields, in IR declaration order.
    pub(crate) properties: Vec<TypeScriptClassProperty>,
    /// Static method bindings, fanned out into one entry per emitted line.
    pub(crate) static_methods: Vec<TypeScriptMethodBinding>,
    /// Instance method bindings, same shape as `static_methods`.
    pub(crate) instance_methods: Vec<TypeScriptMethodBinding>,
    /// The class through each interface it implements (native back end):
    /// `obj.upcast(Interface)`, BAML's `obj.upcast<Interface>()`.
    pub(crate) views: Vec<TsView>,
}

/// A class seen through one interface it implements: every method of that
/// implementation (also the ones the class offers as plain methods),
/// called on the instance `upcast` was called on.
pub(crate) struct TsView {
    /// The interface; its token is what `upcast` takes.
    pub(crate) interface: Name,
    /// The token's `__baml_interface_fqn__`.
    pub(crate) interface_key: String,
    /// The interface's arguments as BAML writes them (`["string"]` for
    /// `Into<string>`), empty for a plain interface.
    pub(crate) args: Vec<String>,
    /// How BAML writes the interface (`Into<string>`).
    pub(crate) interface_text: String,
    pub(crate) instance_methods: Vec<TypeScriptMethodBinding>,
}

pub(crate) struct TypeScriptClassProperty {
    pub(crate) name: String,
    pub(crate) ty: Ty,
    /// The field's type admits `null` (directly or through an alias). Such a
    /// key is optional (`name?: T | null`): the runtime reads an omitted
    /// nullable field as `null`.
    pub(crate) nullable: bool,
    /// Joined `///` doc-comment lines preceding the field.
    pub(crate) docstring: Option<String>,
}

//! `PyClass` — Python class definition.
//!
//! Covers user-code classes and stdlib classes (`baml.http.Response`, …).
//! A class that crosses by its fields renders as a `pydantic.BaseModel`
//! subclass with typed fields; one that crosses by reference
//! (`reflect.Package`, …) renders as a fieldless `BamlOpaque` subclass.

use std::collections::BTreeMap;

use baml_sdkgen_types::{Name, Ty};

use crate::emit::method::PyMethodBinding;

/// Python class definition. G4 populates `body`; 12b populates
/// `static_methods` and `instance_methods`.
pub(crate) struct PyClass {
    /// Python identifier (bare name).
    pub(crate) py_name: String,
    /// Source pool key, retained for debug / routing.
    #[allow(dead_code)]
    pub(crate) source: Name,
    /// `TypeVar` names declared on this class. Empty for non-generic
    /// classes. When populated, the class line gets a
    /// `typing.Generic[T, …]` second base and the leaf-level `TypeVar`
    /// declarations include each name.
    pub(crate) generic_params: Vec<String>,
    /// Raw BAML `TypeVar` names matching `generic_params`.
    pub(crate) wire_generic_params: Vec<String>,
    /// Raw `TypeVar` spelling -> projected Python spelling for annotations.
    pub(crate) type_var_names: BTreeMap<String, String>,
    /// Joined `///` doc-comment lines from the BAML class declaration.
    /// Combined with `PyClassProperty.docstring` from each entry in
    /// `properties` to produce the `"""…"""` Python class docstring;
    /// `Class.__doc__` carries the summary plus an `Attributes:`
    /// section (see `crate::utils::format_class_docstring`).
    pub(crate) docstring: Option<String>,
    /// How an instance is held on the host: as its fields, or as a
    /// reference to the engine's instance.
    pub(crate) body: PyClassBody,
    /// Static method bindings, fanned out into one entry per emitted
    /// line (sync, async, companion sync, companion async, …) in the
    /// final render order. Pre-sorted by the expander so the renderer
    /// is a straight walk.
    pub(crate) static_methods: Vec<PyMethodBinding>,
    /// Instance method bindings, same shape as `static_methods`.
    pub(crate) instance_methods: Vec<PyMethodBinding>,
    /// The class through each interface it implements (native back end):
    /// `obj.upcast(Interface)`, BAML's `obj.upcast<Interface>()`.
    pub(crate) views: Vec<PyView>,
}

impl PyClass {
    /// The method bindings of every view.
    pub(crate) fn view_methods(&self) -> impl Iterator<Item = &PyMethodBinding> {
        self.views
            .iter()
            .flat_map(|v| v.static_methods.iter().chain(&v.instance_methods))
    }

    /// Every type a signature of the class's views names, and each view's
    /// interface token (as a class type, for its import).
    pub(crate) fn view_interface_tys(&self) -> impl Iterator<Item = Ty> + '_ {
        self.views
            .iter()
            .map(|v| Ty::Class(v.interface.clone(), Vec::new().into()))
    }
}

/// A class seen through one interface it implements: every method of that
/// implementation (also the ones the class offers as plain methods), bound
/// to the instance `upcast` was called on.
pub(crate) struct PyView {
    /// The view's class name (private: `_CyborgAsAnimal`).
    pub(crate) py_name: String,
    /// The interface; its token is what `upcast` takes.
    pub(crate) interface: Name,
    /// The token's `__baml_interface_fqn__`.
    pub(crate) interface_key: String,
    /// The interface's arguments as BAML writes them (`["string"]` for
    /// `Into<string>`), empty for a plain interface.
    pub(crate) args: Vec<String>,
    /// How BAML writes the interface (`Into<string>`), for docs and errors.
    pub(crate) interface_text: String,
    pub(crate) static_methods: Vec<PyMethodBinding>,
    pub(crate) instance_methods: Vec<PyMethodBinding>,
}

/// What an emitted class holds, decided by the class's crossing.
pub(crate) enum PyClassBody {
    /// A `pydantic.BaseModel` of the class's fields, in IR declaration order.
    /// Field names are emitted verbatim per 09b §5 ("agent-friendly" naming).
    Fields(Vec<PyClassProperty>),
    /// A standard-library capability the runtime keeps to itself: a
    /// `BamlOpaque` reference to the engine's instance, with no fields (its
    /// declared fields are the runtime's internals) and no public
    /// constructor.
    Opaque,
}

impl PyClass {
    /// The fields the class renders: none for an opaque class.
    pub(crate) fn properties(&self) -> &[PyClassProperty] {
        match &self.body {
            PyClassBody::Fields(properties) => properties,
            PyClassBody::Opaque => &[],
        }
    }
}

pub(crate) struct PyClassProperty {
    /// Projected Python attribute name.
    pub(crate) name: String,
    /// Raw BAML field name used for validation and wire serialization.
    pub(crate) wire_name: String,
    pub(crate) ty: Ty,
    /// Whether the field's top-level BAML type admits `null`. This is kept
    /// separate from its rendered annotation so generator policy never relies
    /// on parsing Python type strings.
    pub(crate) nullable: bool,
    /// Joined `///` doc-comment lines preceding the field. Folded into
    /// the parent `PyClass`'s `"""…"""` docstring under an
    /// `Attributes:` section — never rendered as an inline `# …`
    /// comment next to the field declaration. The visibility rule
    /// for the section lives in `crate::utils::format_class_docstring`.
    pub(crate) docstring: Option<String>,
}

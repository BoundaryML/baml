use borsh::{BorshDeserialize, BorshSerialize};
use indexmap::IndexMap;

use crate::{HeapPtr, ObjectIndex, RuntimeTy, types::TypeValue};

/// A field within a runtime class, carrying type and schema metadata.
// Each bool is one flag attribute of the declaration.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent flag per attribute the source can write; no combination is invalid"
)]
pub struct ClassField {
    pub name: String,
    /// Used by paths that don't care about parametric class type-args
    /// (codegen, `sys_ops` walking, output-format rendering).  For typed
    /// runtime walking against an instance's class type args, use
    /// `field_template` and call `substitute` on it instead.
    pub field_type: RuntimeTy,
    /// Field-type template with `TypeArgRef(N)` leaves for class-level
    /// generic params (`N` indexes into the instance's class type args).
    ///
    /// Populated by emit using the enclosing class's `generic_params`.  For
    /// non-generic classes this is a fully-realized template (no `TypeArgRef`).
    pub field_template: crate::TyTemplate,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,
    pub skip: bool,
    /// `@stream.done`: while streaming, the field holds its default until its
    /// value is complete — an incomplete value is never surfaced.
    pub stream_done: bool,
    /// `@stream.must_exist`: the field has no default, so its class has no
    /// partial parse until the field is present.
    pub must_exist: bool,
    /// `@json.rename`: the field's JSON key, under every naming.
    pub json_rename: Option<String>,
    /// `@json.flatten`: the field holds every key no other field took, and
    /// writes them next to the other fields.
    pub json_flatten: bool,
    /// `@json.fallback`: the field holds the whole object, and is all its
    /// class writes.
    pub json_fallback: bool,
    /// `@@json.omit_nulls` on the class, and the field is optional: it is not
    /// written while it holds `null`.
    pub json_omit_null: bool,
    /// `@trace.redact`: telemetry records a redaction in place of the field's
    /// value.
    pub redact: bool,

    /// The exact `type` operand a runtime-constructed field was built from, so
    /// reflection reads back the definitions it carried, not just its shape.
    #[borsh(skip)]
    pub runtime_type: Option<TypeValue>,

    /// Compile-time typed tags attached to this field, in declaration order.
    pub tags: Vec<TagEntry>,
}

/// What a class's instances are made of.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum ClassBody {
    /// BAML fields, with type and schema metadata: an instance is a cell
    /// with one slot per field, read through
    /// [`InstanceRef`](crate::InstanceRef).
    Fields(Vec<ClassField>),
    /// A `rust class`, of the kind its qualified path maps to: an instance is a
    /// [`RustInstance`](super::RustInstance) holding the kind's payload, which
    /// only the runtime builds.
    RustType(baml_base::RustPayloadKind),
}

/// Why an instance of a class cannot be built from field values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unbuildable {
    /// A `rust class`: its state is Rust's, which only the runtime
    /// builds.
    RustType(baml_base::RustPayloadKind),
    /// A class with fields whose values are the runtime's own (a
    /// `reflect.Package`): it crosses as `crossing`, never by its fields.
    RuntimeOwned(baml_type::ClassCrossing),
}

/// Runtime class representation.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Class {
    /// Where this class is declared inside its package: its namespace path
    /// and item name (a class minted through `reflect` has only the item
    /// name). Its own coordinates, and all of its name it carries — see
    /// [`Self::name`]. Never an identity: that is `type_tag` and the
    /// declaration object itself.
    pub path: super::LocalName,

    /// What the class's instances are made of: BAML fields, or the Rust
    /// state of a `rust class`.
    pub body: ClassBody,

    /// Class-level description for LLM prompt schema rendering.
    pub description: Option<String>,

    /// Class-level serialization alias.
    pub alias: Option<String>,

    /// Class-level source documentation and custom annotations.
    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,

    /// `@@stream.done`: while streaming, an instance is never surfaced until
    /// the whole object is complete.
    pub stream_done: bool,

    /// `@@trace.redact`: telemetry records a redaction in place of every
    /// instance of the class.
    pub redact: bool,

    /// True iff the class declares an in-body `implements baml.panics.Panic {}`.
    pub is_panic: bool,

    /// How the compiler decided an instance crosses the host boundary; a
    /// class built through `reflect` is `Fields`. Read through
    /// [`Self::crossing`], which every crossing in either direction asks.
    pub declared_crossing: baml_type::ClassCrossing,

    /// Set when the class implements `baml.media.Media`, so an instance is
    /// media to prompts, JSON and recordings: the kind of a `baml.media`
    /// class, `Generic` for any other.
    pub media: Option<baml_type::MediaKind>,

    /// This class's head identity: assigned by the linker (`CLASS_BASE +` the
    /// class's object index in the image) or, for a runtime-created class,
    /// minted fresh by the grafter; in a unit it holds the class's own object
    /// operand. Both the `TypeTag` instruction's jump-table dispatch value and
    /// the identity a `TypeHead` referring to this class compares by.
    pub type_tag: baml_type::typetag::TypeTag,

    /// The class's `baml.Cleanup.cleanup` finalizer (BEP-042 / BEP-093), or
    /// `None` for a class that does not implement `baml.Cleanup`. Stored
    /// separately from inherent [`methods`](Self::methods) because `cleanup` is
    /// an interface-impl body; validated against the pool at load
    /// (`Program::validate`), relocated by `relink::visit_object_operands`, and
    /// bound to a heap pointer alongside `methods`.
    pub cleanup: Option<ClassMethodDef>,

    /// Number of generic params the class itself declares (`GenericBox<T>` ⇒ 1,
    /// non-generic ⇒ 0). A method's `display_type_params` are De Bruijn-ordered
    /// as *class params first, then the method's own*, so this count is the
    /// length of that class prefix — it lets the engine split a method's own
    /// generic params (which Gate A must demand) from the inherited class params
    /// (bound by the receiver, never by name). Set at emit time.
    pub generic_param_count: usize,

    /// What this declaration belongs to: its package (a static package's is
    /// assigned at load), or nothing — a class minted through `reflect`,
    /// which then holds its own witness rules. See [`Owner`](super::Owner).
    #[borsh(skip)]
    pub owner: super::Owner,

    /// The class's inherent methods (static and instance, natives included),
    /// by name, in declaration order. Impl-provided methods are not here:
    /// they are reached through the impl rules. A class created at run time
    /// through `reflect` has an empty table.
    ///
    /// This is the class's method surface by identity — how a package's
    /// export table names a method (`FnPath::Method`), and how a consumer
    /// binds one without a rendered spelling.
    pub methods: IndexMap<baml_type::Name, ClassMethodDef>,

    /// Compile-time typed tags attached to this class, in declaration order.
    pub tags: Vec<TagEntry>,

    /// The definition telemetry recorded for this class, made by the first
    /// recorded capture that names it and dropped with the class.
    #[borsh(skip)]
    pub telemetry_definition: btel_types::DefinitionCell,
}

/// One compile-time typed tag attached to a class, field, enum, or variant.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct TagEntry {
    /// The tag class declaration head (bound to its `Object::Class` pointer at load).
    pub tag_class: crate::TypeHead,
    /// Zero-arg pure tag builder thunk function object and bound heap pointer.
    pub builder: ClassMethodDef,
}

/// One inherent method of a [`Class`]: the pooled function on the wire, bound
/// to a pointer at load — exactly as an interface's
/// [`InterfaceMethodDef::default`](super::InterfaceMethodDef::default) becomes
/// its `default_fn`.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ClassMethodDef {
    /// The method's function object, relocated by the linker like any other
    /// cross-object operand (see `relink::visit_object_operands`).
    pub function: ObjectIndex,
    /// The loaded function: null until the pool is bound. Never serialized —
    /// pointers are runtime-only. A GC edge like `default_fn`.
    #[borsh(skip)]
    pub function_ptr: HeapPtr,
}

impl Class {
    /// How an instance crosses the host boundary. A class with a dynamic
    /// tag (declared at run time, through `reflect` or a runtime-compiled
    /// package) crosses as an opaque reference whatever it declares: no host
    /// has its declaration to build or read one by.
    #[must_use]
    pub fn crossing(&self) -> baml_type::ClassCrossing {
        if self.type_tag.is_dynamic() {
            baml_type::ClassCrossing::Opaque
        } else {
            self.declared_crossing
        }
    }

    /// The fields an instance is built from, or why none can be: the one
    /// question every structural builder (decoding, parsing, reflection,
    /// defaults) asks. A class built by reflection declares `Fields` and is
    /// buildable whatever its dynamic tag makes [`Self::crossing`] say.
    pub fn buildable_fields(&self) -> Result<&[ClassField], Unbuildable> {
        match &self.body {
            ClassBody::RustType(kind) => Err(Unbuildable::RustType(*kind)),
            ClassBody::Fields(_) if self.declared_crossing.runtime_owned() => {
                Err(Unbuildable::RuntimeOwned(self.declared_crossing))
            }
            ClassBody::Fields(fields) => Ok(fields),
        }
    }

    /// The fields the class declares, for describing it (reflection,
    /// telemetry, display): none for a `rust class`. Code that builds
    /// an instance asks [`Self::buildable_fields`] instead, which refuses one.
    pub fn declared_fields(&self) -> &[ClassField] {
        match &self.body {
            ClassBody::Fields(fields) => fields,
            ClassBody::RustType(_) => &[],
        }
    }

    /// The fields of a class whose instances are field-backed cells. Only
    /// such an instance's own class is asked, and only a `Fields` class has
    /// them: every builder goes through [`Self::buildable_fields`] or
    /// is the runtime building a class it declared with fields.
    #[track_caller]
    pub fn instance_fields(&self) -> &[ClassField] {
        match &self.body {
            ClassBody::Fields(fields) => fields,
            ClassBody::RustType(kind) => panic!(
                "`{}` is a `rust class` of kind `{}`, which has no `Instance`s",
                self.path,
                kind.spelling().unwrap_or("Foreign"),
            ),
        }
    }

    /// How this class is named: its path under its package's display name
    /// for a class a package declares (`ai.PromptMessage`), the bare path for
    /// one no package owns (`Person`). Display and boundary spelling only —
    /// see [`declaration_name`](super::declaration_name).
    #[must_use]
    pub fn name(&self) -> crate::DeclarationName {
        self.owner.name_of(&self.path)
    }

    /// This class's `baml.Cleanup.cleanup` finalizer, if it implements
    /// `baml.Cleanup`. The class is the identity here — nothing renders a name
    /// to find the function.
    #[must_use]
    pub fn cleanup(&self) -> Option<HeapPtr> {
        self.cleanup.as_ref().map(|method| method.function_ptr)
    }
}

impl std::fmt::Display for Class {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<class {}>", self.name())
    }
}

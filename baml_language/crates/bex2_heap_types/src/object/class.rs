use baml_type::TyTemplate;
use bitflags::bitflags;

use crate::{
    ObjectHeader, ObjectTail, PackageObject, RawFunctionObject, SharedStr, ThinAccess, ThinPtr,
    TypeHead, TypeTag,
    arena::{ArenaList, ArenaMap, ArenaOption},
};

/// One baked typed tag attached to a class, field, enum, variant, or
/// function.
#[derive(crate::Bake)]
#[repr(C)]
pub struct TagEntry {
    /// Concrete `ClassObject` of the tag class.
    pub tag_class: ThinPtr<ClassObject>,
    /// Zero-arg pure thunk returning a fresh GC-allocated instance of `tag_class`.
    pub build: ThinPtr<RawFunctionObject>,
}

#[derive(ThinAccess, crate::Bake)]
#[bake(object_layout = Class)]
#[repr(C, align(16))]
pub struct ClassObject {
    pub(crate) header: ObjectHeader,
    pub field_count: u16,
    /// TODO: do we need names/bounds at runtime?
    pub type_args: u16,
    pub kind: ClassKind,

    pub type_tag: TypeTag,
    pub name: SharedStr,
    /// The owning package, or `None` if this is an anonymous class.
    pub package: Option<ThinPtr<PackageObject>>,
    /// `None` if this is an anonymous class or if it is empty.
    ///
    /// For `pkg.path1.path2.MyClass` this is `"path1.path2"`
    pub namespace_path: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    /// While a `ClassObject` may live outside an arena,
    /// those that do (built via `reflect.Class` and friends) cannot have methods.
    ///
    /// At most `1<<32 - 1` methods
    pub methods: ArenaMap<SharedStr, ThinPtr<RawFunctionObject>>,
    /// Which method is its `baml.Drop` finalizer
    pub drop_hook: ArenaOption<u32>,
    /// Baked typed `@` tags attached to this class, in declaration order.
    pub tags: ArenaList<TagEntry>,
    pub rust_payload: RustPayloadKind,
    /// Empty for rust type classes
    /// Of length [`ClassObject::field_count`]
    pub fields: [ClassField],
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassField {
    pub name: SharedStr,
    pub ty: TyTemplate<TypeHead>,
    pub docstring: Option<SharedStr>,
    pub attrs: ClassFieldAttributes,
    /// Baked typed `@` tags attached to this field, in declaration order.
    pub tags: ArenaList<TagEntry>,
}

/// Derived hot-path JSON/SAP attribute hints on a [`ClassField`], computed at
/// compile time from the field's resolved `@baml.json.*` and `@sap.*` tags.
#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassFieldAttributes {
    /// `@sap.Alias`: the field's aliased wire key.
    pub alias: Option<SharedStr>,
    /// `@sap.Skip`: excluded from aliased JSON / LLM schemas.
    pub skip: bool,
    /// `@baml.json.Rename`: the field's JSON key, under every naming.
    pub json_rename: Option<SharedStr>,
    /// `@baml.json.Flatten`: the field holds every key no other field took, and
    /// writes them next to the other fields.
    pub json_flatten: bool,
    /// `@baml.json.Fallback`: the field holds the whole object, and is all its
    /// class writes.
    pub json_fallback: bool,
    /// `@baml.json.OmitNulls` on the class, and the field is optional: it is
    /// not written while it holds `null`.
    pub json_omit_null: bool,
}

// SAFETY: the tail is the fields.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ClassObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.field_count)
    }
}

bitflags! {
    /// What a class object describes.
    #[derive(Clone, Copy)]
    #[repr(transparent)]
    pub struct ClassKind: u16 {
        /// A class whose state is Rust's: an instance is a
        /// [`RustInstanceObject`](crate::RustInstanceObject).
        const RUST = 1 << 0;
        /// A class of `baml.panics`: what a handler that takes every error
        /// lets pass.
        const PANIC = 1 << 1;
    }
}

#[repr(u8)]
pub enum RustPayloadKind {
    None = 0,
    Todo,
}

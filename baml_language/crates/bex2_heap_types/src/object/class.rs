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
    pub type_args: u16,
    pub kind: ClassKind,

    pub type_tag: TypeTag,
    pub name: SharedStr,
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
    pub drop_hook: ArenaOption<u32>,
    pub tags: ArenaList<TagEntry>,
    pub rust_payload: RustPayloadKind,
    pub fields: [ClassField],
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassField {
    pub name: SharedStr,
    pub ty: TyTemplate<TypeHead>,
    pub docstring: Option<SharedStr>,
    pub attrs: ClassFieldAttributes,
    pub tags: ArenaList<TagEntry>,
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassFieldAttributes {
    pub alias: Option<SharedStr>,
    pub skip: bool,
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

use baml_type::TyTemplate;
use bitflags::bitflags;

use crate::{
    ObjectHeader, ObjectTail, PackageObject, RawFunctionObject, SharedStr, ThinAccess, ThinPtr,
    TypeHead, TypeTag,
    arena::{ArenaMap, ArenaOption},
};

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
    pub namespace_path: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    pub methods: ArenaMap<SharedStr, ThinPtr<RawFunctionObject>>,
    pub cleanup: ArenaOption<u32>,
    pub attrs: ClassAttributes,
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
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassFieldAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<SharedStr>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub redact: bool,

    pub other: (),
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct ClassAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    pub stream_done: bool,

    pub redact: bool,
    pub other: (),
}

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
        const RUST = 1 << 0;
        const PANIC = 1 << 1;
    }
}

#[repr(u8)]
pub enum RustPayloadKind {
    None = 0,
    Todo,
}

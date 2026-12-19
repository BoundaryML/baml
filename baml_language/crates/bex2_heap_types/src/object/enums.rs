use crate::{
    Bake, ObjectHeader, ObjectLayout, ObjectTail, PackageObject, SharedStr, ThinAccess, ThinPtr,
    TypeTag,
};

#[derive(ThinAccess, Bake)]
#[bake(object_layout = Enum)]
#[repr(C, align(16))]
pub struct EnumObject {
    pub(crate) header: ObjectHeader,
    pub count: u32,
    pub type_tag: TypeTag,
    pub name: SharedStr,
    pub package: Option<ThinPtr<PackageObject>>,
    pub namespace_path: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    pub attrs: EnumAttributes,
    pub variants: [ThinPtr<EnumVariantObject>],
}

#[derive(Bake)]
#[repr(C)]
pub struct EnumAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    pub other: (),
}

#[expect(unsafe_code)]
unsafe impl ObjectTail for EnumObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.count)
    }
}

#[derive(Bake)]
#[bake(object_layout = EnumVariant)]
#[repr(C, align(16))]
pub struct EnumVariantObject {
    pub(crate) header: ObjectHeader,
    pub index: u32,
    pub type_tag: TypeTag,
    pub owner: ThinPtr<EnumObject>,
    pub name: SharedStr,
    pub docstring: Option<SharedStr>,
    pub attrs: EnumVariantAttributes,
}

impl EnumVariantObject {
    pub const fn new(
        index: u32,
        type_tag: TypeTag,
        owner: ThinPtr<EnumObject>,
        name: SharedStr,
        docstring: Option<SharedStr>,
        attrs: EnumVariantAttributes,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::EnumVariant),
            index,
            type_tag,
            owner,
            name,
            docstring,
            attrs,
        }
    }
}

#[derive(Bake)]
#[repr(C)]
pub struct EnumVariantAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    pub skip: bool,
    pub json_rename: Option<SharedStr>,
    pub other: (),
}

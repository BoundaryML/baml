use crate::{
    Bake, ObjectHeader, ObjectLayout, ObjectTail, PackageObject, SharedStr, TagEntry, ThinAccess,
    ThinPtr, TypeTag, arena::ArenaList,
};

#[derive(ThinAccess, Bake)]
#[bake(object_layout = Enum)]
#[repr(C, align(16))]
pub struct EnumObject {
    pub(crate) header: ObjectHeader,
    pub count: u32,
    pub type_tag: TypeTag,
    pub name: SharedStr,
    /// The owning package, or `None` if this is an anonymous enum.
    pub package: Option<ThinPtr<PackageObject>>,
    /// `None` if this is an anonymous enum or if it is empty.
    ///
    /// For `pkg.path1.path2.MyEnum` this is `"path1.path2"`
    pub namespace_path: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    pub attrs: EnumAttributes,
    /// Baked typed `@@` tags attached to this enum, in declaration order.
    pub tags: ArenaList<TagEntry>,
    /// Of length [`EnumObject::count`]
    pub variants: [ThinPtr<EnumVariantObject>],
}

#[derive(Bake)]
#[repr(C)]
pub struct EnumAttributes {
    /// Enum-level description.
    pub description: Option<SharedStr>,
    /// Enum-level serialization alias.
    pub alias: Option<SharedStr>,
    /// TODO
    pub other: (),
}

// SAFETY: the tail is the variants.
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
    /// Same as that of its owner; replicated here for performance reasons
    pub type_tag: TypeTag,
    pub owner: ThinPtr<EnumObject>,
    pub name: SharedStr,
    pub docstring: Option<SharedStr>,
    pub attrs: EnumVariantAttributes,
    /// Baked typed `@` tags attached to this variant, in declaration order.
    pub tags: ArenaList<TagEntry>,
}

impl EnumVariantObject {
    pub const fn new(
        index: u32,
        type_tag: TypeTag,
        owner: ThinPtr<EnumObject>,
        name: SharedStr,
        docstring: Option<SharedStr>,
        attrs: EnumVariantAttributes,
        tags: ArenaList<TagEntry>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::EnumVariant),
            index,
            type_tag,
            owner,
            name,
            docstring,
            attrs,
            tags,
        }
    }
}

#[derive(Bake)]
#[repr(C)]
pub struct EnumVariantAttributes {
    /// Variant-level description.
    pub description: Option<SharedStr>,
    /// Variant-level serialization alias.
    pub alias: Option<SharedStr>,
    pub skip: bool,
    pub json_rename: Option<SharedStr>,
    /// TODO
    pub other: (),
}

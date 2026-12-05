use core::ptr;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, SharedStr, ThinAccess, ThinPtr,
    TombstoneObject, TypeTag, align_up_16,
};

#[derive(ThinAccess)]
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
    /// Of length [`EnumObject::count`]
    pub variants: [ThinPtr<EnumVariantObject>],
}

impl EnumObject {
    pub const VARIANTS_OFFSET: usize = tail_offset_of!(Self, variants);

    /// Total 16-byte-aligned allocation size in bytes for an [`EnumObject`]
    /// with `count` trailing variant pointers.
    #[inline]
    pub const fn alloc_size(count: usize) -> usize {
        align_up_16(
            Self::VARIANTS_OFFSET + count * ::core::mem::size_of::<ThinPtr<EnumVariantObject>>(),
        )
    }

    /// Returns a mutable pointer to trailing variant pointer `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, 16-byte-aligned [`EnumObject`] allocation.
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn variants_ptr_raw(ptr: *mut u8) -> *mut ThinPtr<EnumVariantObject> {
        // SAFETY: caller's contract.
        unsafe {
            ptr.add(Self::VARIANTS_OFFSET)
                .cast::<ThinPtr<EnumVariantObject>>()
        }
    }

    /// Initializes the prefix fields (everything before `variants`) of a
    /// freshly allocated [`EnumObject`].
    ///
    /// # Safety
    ///
    /// - `ptr` must point to a 16-byte-aligned allocation of at least
    ///   `Self::alloc_size(count as usize)` bytes with exclusive access.
    /// - The caller must initialize all `count` trailing variant pointers
    ///   before exposing a shared reference to the object.
    #[expect(unsafe_code, clippy::too_many_arguments, clippy::cast_ptr_alignment)]
    pub unsafe fn init_prefix(
        ptr: *mut u8,
        count: u32,
        type_tag: TypeTag,
        name: SharedStr,
        package: Option<ThinPtr<PackageObject>>,
        namespace_path: Option<SharedStr>,
        docstring: Option<SharedStr>,
        attrs: EnumAttributes,
    ) {
        let prefix = ptr::slice_from_raw_parts_mut(ptr.cast::<TombstoneObject>(), 0) as *mut Self;
        // SAFETY: caller's contract.
        unsafe {
            (&raw mut (*prefix).header).write(ObjectHeader::new(ObjectLayout::Enum));
            (&raw mut (*prefix).count).write(count);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).name).write(name);
            (&raw mut (*prefix).package).write(package);
            (&raw mut (*prefix).namespace_path).write(namespace_path);
            (&raw mut (*prefix).docstring).write(docstring);
            (&raw mut (*prefix).attrs).write(attrs);
        }
    }
}

#[derive(Default)]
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

#[derive(Default)]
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

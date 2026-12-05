use std::{num::NonZeroU32, ptr, sync::RwLock};

use baml_type::TyTemplate;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, RawFunctionObject, SharedStr,
    ThinAccess, ThinPtr, TombstoneObject, TypeHead, TypeTag, align_up_16, arena::ArenaList,
};

/// A call of an interface method is resolved here, not on the class of the
/// receiver: an implementor need not be a class (`implement<T> I for T[]`),
/// and a rule can match a type that did not exist when the rule was written.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct InterfaceObject {
    pub(crate) header: ObjectHeader,
    /// TODO: do we need bounds in the runtime object?
    pub type_args: u16,
    /// TODO: do we need types/names in the runtime object?
    pub field_count: u16,
    /// TODO: do we need bounds/defaults in the runtime object?
    pub associated_types: u16,

    pub type_tag: TypeTag,
    pub name: SharedStr,
    pub package: ThinPtr<PackageObject>,
    /// `None` if it is empty.
    ///
    /// For `pkg.path1.path2.MyInterface` this is `"path1.path2"`
    pub namespace_path: Option<SharedStr>,
    pub static_rules: ArenaList<ImplRuleObject>,
    pub dynamic_rules: RwLock<Option<ThinPtr<ImplRuleTableObject>>>,
    pub method_count: u32,
    /// Length is `method_count`, in declaration order. A method index is a
    /// position here.
    pub methods: [InterfaceMethod],
}

impl InterfaceObject {
    pub const METHODS_OFFSET: usize = tail_offset_of!(Self, methods);

    /// Total 16-byte-aligned allocation size in bytes for an [`InterfaceObject`]
    /// with `method_count` trailing [`InterfaceMethod`]s.
    #[inline]
    pub const fn alloc_size(method_count: usize) -> usize {
        align_up_16(Self::METHODS_OFFSET + method_count * ::core::mem::size_of::<InterfaceMethod>())
    }

    /// Returns a mutable pointer to trailing method `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, 16-byte-aligned [`InterfaceObject`] allocation.
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn methods_ptr_raw(ptr: *mut u8) -> *mut InterfaceMethod {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::METHODS_OFFSET).cast::<InterfaceMethod>() }
    }

    /// Initializes the prefix fields (everything before `methods`) of a
    /// freshly allocated [`InterfaceObject`].
    ///
    /// # Safety
    ///
    /// - `ptr` must point to a 16-byte-aligned allocation of at least
    ///   `Self::alloc_size(method_count as usize)` bytes with exclusive access.
    /// - The caller must initialize all `method_count` trailing
    ///   [`InterfaceMethod`]s before exposing a shared reference.
    #[expect(unsafe_code, clippy::too_many_arguments, clippy::cast_ptr_alignment)]
    pub unsafe fn init_prefix(
        ptr: *mut u8,
        type_args: u16,
        field_count: u16,
        associated_types: u16,
        type_tag: TypeTag,
        name: SharedStr,
        package: ThinPtr<PackageObject>,
        namespace_path: Option<SharedStr>,
        static_rules: ArenaList<ImplRuleObject>,
        method_count: u32,
    ) {
        let prefix = ptr::slice_from_raw_parts_mut(ptr.cast::<TombstoneObject>(), 0) as *mut Self;
        // SAFETY: caller's contract.
        unsafe {
            (&raw mut (*prefix).header).write(ObjectHeader::new(ObjectLayout::Interface));
            (&raw mut (*prefix).type_args).write(type_args);
            (&raw mut (*prefix).field_count).write(field_count);
            (&raw mut (*prefix).associated_types).write(associated_types);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).name).write(name);
            (&raw mut (*prefix).package).write(package);
            (&raw mut (*prefix).namespace_path).write(namespace_path);
            (&raw mut (*prefix).static_rules).write(static_rules);
            (&raw mut (*prefix).dynamic_rules).write(RwLock::new(None));
            (&raw mut (*prefix).method_count).write(method_count);
        }
    }
}

// SAFETY: the tail is the methods.
#[expect(unsafe_code)]
unsafe impl ObjectTail for InterfaceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.method_count)
    }
}

#[repr(C)]
pub struct InterfaceMethod {
    pub name: SharedStr,
    /// The default body. `None` if an implementor must provide the method.
    pub default_fn: Option<ThinPtr<RawFunctionObject>>,
}
const _: () = assert!(::core::mem::size_of::<InterfaceMethod>() == 16);

/// An associated type's position in the declaration of its interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct AssocIndex(u32);

impl AssocIndex {
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// A field's position among the slots of an instance, type parameters
/// included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct SlotIndex(u32);

impl SlotIndex {
    pub const fn new(index: u32) -> Self {
        Self(index)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// One `implement ... for ...`.
///
/// Its lists are in the arena of `owner`.
#[repr(C, align(16))]
pub struct ImplRuleObject {
    pub(crate) header: ObjectHeader,
    pub interface_type_tag: TypeTag,
    pub interface: ThinPtr<InterfaceObject>,
    /// The package that declares the rule, which need not be that of the
    /// interface.
    pub owner: ThinPtr<PackageObject>,
    /// What implements the interface, over the type parameters of the rule:
    /// `Wrap<T>`, `T[]`, `Foo`.
    pub for_ty_pattern: TyTemplate<TypeHead>,
    /// Per type parameter of the rule, the interfaces its argument must
    /// implement.
    pub generic_param_bounds: ArenaList<ArenaList<InterfaceBound>>,
    pub interface_args: ArenaList<TyTemplate<TypeHead>>,
    /// What `Self.Item` reduces through.
    pub interface_assoc: ArenaList<AssocBinding<TyTemplate<TypeHead>>>,
    /// Indexed by the method index of the interface. `None` adopts the
    /// `default_fn` of the interface.
    pub methods: ArenaList<Option<MethodImpl>>,
    /// Interface field index to the slot of the implementor.
    pub field_links: ArenaList<SlotIndex>,
}

impl ImplRuleObject {
    #[expect(clippy::too_many_arguments)]
    pub const fn new(
        interface_type_tag: TypeTag,
        interface: ThinPtr<InterfaceObject>,
        owner: ThinPtr<PackageObject>,
        for_ty_pattern: TyTemplate<TypeHead>,
        generic_param_bounds: ArenaList<ArenaList<InterfaceBound>>,
        interface_args: ArenaList<TyTemplate<TypeHead>>,
        interface_assoc: ArenaList<AssocBinding<TyTemplate<TypeHead>>>,
        methods: ArenaList<Option<MethodImpl>>,
        field_links: ArenaList<SlotIndex>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::ImplRule),
            interface_type_tag,
            interface,
            owner,
            for_ty_pattern,
            generic_param_bounds,
            interface_args,
            interface_assoc,
            methods,
            field_links,
        }
    }
}

pub struct MethodImpl {
    pub function: ThinPtr<RawFunctionObject>,
    /// The type arguments the method was compiled against, over the type
    /// parameters of the rule.
    pub frame: ArenaList<TyTemplate<TypeHead>>,
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ImplRuleTableObject {
    pub(crate) header: ObjectHeader,
    pub len: NonZeroU32,
    pub rules: [ThinPtr<ImplRuleObject>],
}

impl ImplRuleTableObject {
    pub const RULES_OFFSET: usize = tail_offset_of!(Self, rules);

    #[inline]
    pub const fn alloc_size(len: usize) -> usize {
        align_up_16(Self::RULES_OFFSET + len * ::core::mem::size_of::<ThinPtr<ImplRuleObject>>())
    }
}

// SAFETY: the tail is the rules.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ImplRuleTableObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.len.get())
    }
}

/// An associated type pinned to a type.
pub struct AssocBinding<T> {
    pub member: AssocIndex,
    pub ty: T,
}

/// An interface at given arguments, with the associated types it pins.
pub struct InterfaceBound<T = TyTemplate<TypeHead>> {
    pub interface: ThinPtr<InterfaceObject>,
    pub args: ArenaList<T>,
    pub assoc: ArenaList<AssocBinding<T>>,
}

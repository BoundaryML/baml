use std::num::NonZeroU32;

use baml_type::TyTemplate;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, RawFunctionObject, Ref, SharedStr,
    ThinAccess, ThinPtr, TypeHead, TypeTag,
    arena::{ArenaList, ArenaOption},
    ptr::AtomicOptionThinPtr,
};

/// A call of an interface method is resolved here, not on the class of the
/// receiver: an implementor need not be a class (`implement<T> I for T[]`),
/// and a rule can match a type that did not exist when the rule was written.
#[derive(ThinAccess, crate::Bake)]
#[bake(object_layout = Interface)]
#[repr(C, align(16))]
pub struct InterfaceObject {
    pub(crate) header: ObjectHeader,
    pub type_args: u16,
    pub field_count: u16,
    pub associated_types: u16,

    pub type_tag: TypeTag,
    pub name: SharedStr,
    pub package: ThinPtr<PackageObject>,
    /// `None` if it is empty.
    ///
    /// For `pkg.path1.path2.MyInterface` this is `"path1.path2"`
    pub namespace_path: Option<SharedStr>,
    pub static_rules: ArenaList<ImplRuleObject>,
    pub dynamic_rules: AtomicOptionThinPtr<ImplRuleTableObject>,
    pub method_count: u32,
    /// The code of a [`baml_type::Derivable`], read through
    /// `derives`. Fits in the padding after `method_count`
    /// (0 bytes added).
    pub derivable: u8,
    pub has_default_impl: u8,
    /// Per-method fallback function table for `default implements<T> I for T`
    /// (length `method_count` when `has_default_impl != 0`, empty otherwise).
    /// Zero per-type vtable entries are emitted for non-explicit implementors.
    pub default_impl_methods: ArenaList<Option<ThinPtr<RawFunctionObject>>>,
    /// Length is `method_count`, in declaration order. A method index is a
    /// position here.
    pub methods: [InterfaceMethod],
}

impl Ref<'_, InterfaceObject> {
    /// Which types have this interface because of what they are made of.
    pub fn derives(self) -> Option<baml_type::Derivable> {
        baml_type::Derivable::from_code(*self.derivable())
    }
}

// SAFETY: the tail is the methods.
#[expect(unsafe_code)]
unsafe impl ObjectTail for InterfaceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.method_count)
    }
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct InterfaceMethod {
    pub name: SharedStr,
    pub default_fn: Option<ThinPtr<RawFunctionObject>>,
}
const _: () = assert!(::core::mem::size_of::<InterfaceMethod>() == 16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
#[derive(crate::Bake)]
#[bake(object_layout = ImplRule)]
#[repr(C, align(16))]
pub struct ImplRuleObject {
    pub(crate) header: ObjectHeader,
    pub interface_type_tag: TypeTag,
    pub interface: ThinPtr<InterfaceObject>,
    /// The package that declares the rule, which need not be that of the
    /// interface.
    pub owner: ThinPtr<PackageObject>,
    pub for_ty_pattern: TyTemplate<TypeHead>,
    pub generic_param_bounds: ArenaList<ArenaList<InterfaceBound>>,
    pub interface_args: ArenaList<TyTemplate<TypeHead>>,
    pub interface_assoc: ArenaList<AssocBinding<TyTemplate<TypeHead>>>,
    /// Indexed by the method index of the interface. `None` adopts the
    /// `default_fn` of the interface.
    pub methods: ArenaList<ArenaOption<MethodImpl>>,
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
        methods: ArenaList<ArenaOption<MethodImpl>>,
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

#[derive(crate::Bake)]
#[repr(C)]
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

// SAFETY: the tail is the rules.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ImplRuleTableObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.len.get())
    }
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct AssocBinding<T> {
    pub member: AssocIndex,
    pub ty: T,
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct InterfaceBound<T = TyTemplate<TypeHead>> {
    pub interface: ThinPtr<InterfaceObject>,
    pub args: ArenaList<T>,
    pub assoc: ArenaList<AssocBinding<T>>,
}

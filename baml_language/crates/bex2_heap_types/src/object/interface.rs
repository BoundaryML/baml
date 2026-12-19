use std::num::NonZeroU32;

use baml_type::{StructuralInterface, TyTemplate};

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, RawFunctionObject, SharedStr,
    ThinAccess, ThinPtr, TypeHead, TypeTag,
    arena::{ArenaList, ArenaOption},
    ptr::AtomicOptionThinPtr,
};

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
    pub namespace_path: Option<SharedStr>,
    pub static_rules: ArenaList<ImplRuleObject>,
    pub dynamic_rules: AtomicOptionThinPtr<ImplRuleTableObject>,
    pub method_count: u32,
    pub structural_default: ArenaOption<StructuralInterface>,
    pub methods: [InterfaceMethod],
}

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

#[derive(crate::Bake)]
#[bake(object_layout = ImplRule)]
#[repr(C, align(16))]
pub struct ImplRuleObject {
    pub(crate) header: ObjectHeader,
    pub interface_type_tag: TypeTag,
    pub interface: ThinPtr<InterfaceObject>,
    pub owner: ThinPtr<PackageObject>,
    pub for_ty_pattern: TyTemplate<TypeHead>,
    pub generic_param_bounds: ArenaList<ArenaList<InterfaceBound>>,
    pub interface_args: ArenaList<TyTemplate<TypeHead>>,
    pub interface_assoc: ArenaList<AssocBinding<TyTemplate<TypeHead>>>,
    pub methods: ArenaList<ArenaOption<MethodImpl>>,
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
    pub frame: ArenaList<TyTemplate<TypeHead>>,
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ImplRuleTableObject {
    pub(crate) header: ObjectHeader,
    pub len: NonZeroU32,
    pub rules: [ThinPtr<ImplRuleObject>],
}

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

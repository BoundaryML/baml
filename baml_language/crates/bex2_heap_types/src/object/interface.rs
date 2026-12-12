use std::{num::NonZeroU32, sync::RwLock};

use baml_type::{StructuralInterface, TyTemplate};

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, RawFunctionObject, SharedStr,
    ThinAccess, ThinPtr, TypeHead, TypeTag, arena::ArenaList,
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
    pub dynamic_rules: DynamicRules,
    pub method_count: u32,
    /// Language structural default kind (`ToString`, `ToJson`, `FromJson`, `Equals`,
    /// `Hash`, `Compare`), if this interface provides a runtime structural fallback.
    /// Occupies the existing 4-byte padding hole after `method_count` (0 bytes added).
    pub structural_default: Option<StructuralInterface>,
    /// Length is `method_count`, in declaration order. A method index is a
    /// position here.
    pub methods: [InterfaceMethod],
}

// SAFETY: the tail is the methods.
#[expect(unsafe_code)]
unsafe impl ObjectTail for InterfaceObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.method_count)
    }
}

/// The lock over the rules of an interface that are added at run time, padded
/// to 24 bytes so that the methods of an [`InterfaceObject`] start at the same
/// offset on every target (the size of an `RwLock` depends on the platform).
#[repr(C, align(8))]
pub struct DynamicRules {
    lock: RwLock<Option<ThinPtr<ImplRuleTableObject>>>,
    _pad: [u8; DYNAMIC_RULES_PAD],
}

const DYNAMIC_RULES_SIZE: usize = 24;
const DYNAMIC_RULES_PAD: usize =
    DYNAMIC_RULES_SIZE - ::core::mem::size_of::<RwLock<Option<ThinPtr<ImplRuleTableObject>>>>();
const _: () = assert!(::core::mem::size_of::<DynamicRules>() == DYNAMIC_RULES_SIZE);

impl DynamicRules {
    pub const fn new(rules: Option<ThinPtr<ImplRuleTableObject>>) -> Self {
        Self {
            lock: RwLock::new(rules),
            _pad: [0; DYNAMIC_RULES_PAD],
        }
    }
}

impl ::core::ops::Deref for DynamicRules {
    type Target = RwLock<Option<ThinPtr<ImplRuleTableObject>>>;

    fn deref(&self) -> &Self::Target {
        &self.lock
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

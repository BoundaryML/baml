use std::ptr::NonNull;

use baml_type::TyTemplate;

use crate::{
    ClassObject, ImplRuleObject, InterfaceBound, InterfaceObject, LocalName, ObjectHeader,
    ObjectLayout, ObjectTail, PackageObject, SharedStr, SharedValue, ThinAccess, ThinArc, ThinPtr,
    TypeObject, Value, align_up_16, arena::ArenaList,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct CalleeLayout([u8; 6]);

impl CalleeLayout {
    pub const EMPTY: Self = Self([0; 6]);

    pub const fn new(bytes: [u8; 6]) -> Self {
        Self(bytes)
    }

    pub const fn raw(self) -> [u8; 6] {
        self.0
    }
}

/// The address of compiled code that a call jumps to. Never a heap address,
/// so the collector leaves it alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct EntryPoint(NonNull<u8>);

// SAFETY: an `EntryPoint` points to immutable compiled machine code.
#[expect(unsafe_code)]
unsafe impl Send for EntryPoint {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl Sync for EntryPoint {}

impl EntryPoint {
    pub const fn from_ptr(ptr: NonNull<u8>) -> Self {
        Self(ptr)
    }

    pub const fn as_ptr(self) -> *const u8 {
        self.0.as_ptr().cast_const()
    }

    pub const fn as_non_null(self) -> NonNull<u8> {
        self.0
    }
}

/// What a function is: one per function, whatever it is called with.
///
/// Every callable has its `entry` at offset 8 and is itself the closure word,
/// so one call sequence serves all of them.
#[repr(C, align(16))]
pub struct RawFunctionObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    /// What a call through this object jumps to: the function itself.
    pub entry: EntryPoint,
    pub identity: FunctionIdentity,
    pub owner: ThinPtr<PackageObject>,
    pub namespace: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    // TODO: telemetry stuff here
    // TODO: debug info here
    pub type_args: ArenaList<RawFunctionTypeParam>,
    /// All positional args must come before all kwargs
    pub value_args: ArenaList<RawFunctionValueParam>,
    /// How many variable cells a closure of it captures.
    pub capture_count: u32,
}
const _: () = assert!(::core::mem::offset_of!(RawFunctionObject, entry) == 8);

impl RawFunctionObject {
    #[expect(clippy::too_many_arguments)]
    pub const fn new(
        layout: CalleeLayout,
        entry: EntryPoint,
        identity: FunctionIdentity,
        owner: ThinPtr<PackageObject>,
        namespace: Option<SharedStr>,
        docstring: Option<SharedStr>,
        type_args: ArenaList<RawFunctionTypeParam>,
        value_args: ArenaList<RawFunctionValueParam>,
        capture_count: u32,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::RawFunction),
            layout,
            entry,
            identity,
            owner,
            namespace,
            docstring,
            type_args,
            value_args,
            capture_count,
        }
    }
}

#[repr(C)]
pub struct RawFunctionTypeParam {
    pub name: SharedStr,
    pub bounds: ArenaList<InterfaceBound>,
}

#[repr(C)]
pub struct RawFunctionValueParam {
    pub name: SharedStr,
    /// If `true`, then `OmittedArg` may be passed here
    pub is_kwarg: bool,
    pub ty: TyTemplate,
}

#[repr(C, u8)]
pub enum FunctionIdentity {
    Free(LocalName),
    ClassMethod {
        class: ThinPtr<ClassObject>,
        name: SharedStr,
    },
    InterfaceDefaultMethod {
        interface: ThinPtr<InterfaceObject>,
        name: SharedStr,
    },
    ImplMethod {
        impl_rule: ThinPtr<ImplRuleObject>,
        name: SharedStr,
    },
    Lambda {
        parent: ThinPtr<RawFunctionObject>,
        ordinal: u32,
    },
    TaggedTemplateBody {
        parent: ThinPtr<RawFunctionObject>,
        ordinal: u32,
    },
    /// Package initializer
    Init,
    InitLet(LocalName),
    InitText,
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ClosureObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    /// The body of the function, which reads its captures from this object.
    pub entry: EntryPoint,
    /// Backing raw function, or `None` for synthetic/test closures.
    pub function: Option<ThinPtr<RawFunctionObject>>,
    /// Number of captured 16-byte [`SharedValue`] slots in `captures`.
    pub capture_count: u32,
    /// Captured [`SharedValue`] slots, length is `capture_count`.
    pub captures: [SharedValue],
}
const _: () = assert!(::core::mem::offset_of!(ClosureObject, entry) == 8);
const _: () = assert!(::core::mem::offset_of!(ClosureObject, function) == 16);
const _: () = assert!(::core::mem::offset_of!(ClosureObject, capture_count) == 24);
const _: () = assert!(tail_offset_of!(ClosureObject, captures) == 32);

impl ClosureObject {
    pub const CAPTURES_OFFSET: usize = tail_offset_of!(Self, captures);

    /// Total 16-byte-aligned allocation size in bytes for `cap_count` captures.
    #[inline]
    pub const fn alloc_size(cap_count: usize) -> usize {
        Self::CAPTURES_OFFSET + cap_count * ::core::mem::size_of::<SharedValue>()
    }

    /// Returns a mutable pointer to capture slot `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`ClosureObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn captures_ptr(ptr: *mut Self) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).captures).cast::<SharedValue>() }
    }

    /// Returns a mutable pointer to capture slot `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`ClosureObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn captures_ptr_raw(ptr: *mut u8) -> *mut SharedValue {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::CAPTURES_OFFSET).cast::<SharedValue>() }
    }
}

// These callables own nothing, so releasing one never needs to inspect its
// function (which may be gone by the time the callable is entombed).
const _: () = assert!(!::core::mem::needs_drop::<ClosureObject>());
const _: () = assert!(!::core::mem::needs_drop::<BoundMethodObject>());
const _: () = assert!(!::core::mem::needs_drop::<RealizedFunctionObject>());

// SAFETY: the tail is the `capture_count` captured value slots.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ClosureObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.capture_count)
    }
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct BoundMethodObject {
    pub(crate) header: ObjectHeader,
    /// Layout of the callee without its receiver
    pub layout: CalleeLayout,
    /// A stub that passes `receiver` and `type_args` and calls the method.
    pub entry: EntryPoint,
    pub function: ThinPtr<RawFunctionObject>,
    pub receiver: Value,
    /// Length is `function.type_args.len()`.
    pub type_args: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(BoundMethodObject, entry) == 8);
const _: () = assert!(::core::mem::offset_of!(BoundMethodObject, receiver) == 32);
const _: () = assert!(tail_offset_of!(BoundMethodObject, type_args) == 48);

impl BoundMethodObject {
    pub const TYPE_ARGS_OFFSET: usize = tail_offset_of!(Self, type_args);

    /// Total 16-byte-aligned allocation size in bytes for `type_args` type arguments.
    #[inline]
    pub const fn alloc_size(type_args: usize) -> usize {
        align_up_16(
            Self::TYPE_ARGS_OFFSET + type_args * ::core::mem::size_of::<ThinPtr<TypeObject>>(),
        )
    }

    /// Returns a mutable pointer to type argument `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`BoundMethodObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn type_args_ptr(ptr: *mut Self) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).type_args).cast::<ThinPtr<TypeObject>>() }
    }

    /// Returns a mutable pointer to type argument `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`BoundMethodObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn type_args_ptr_raw(ptr: *mut u8) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe {
            ptr.add(Self::TYPE_ARGS_OFFSET)
                .cast::<ThinPtr<TypeObject>>()
        }
    }
}

// SAFETY: the tail is the type arguments of the function.
#[expect(unsafe_code)]
unsafe impl ObjectTail for BoundMethodObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        // SAFETY: by the caller's contract the function is allocated.
        let function = unsafe { prefix.function.as_ref() };
        function.type_args.len()
    }
}

/// A generic function with its type arguments given.
#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct RealizedFunctionObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    /// A stub that passes `type_args` and calls the function.
    pub entry: EntryPoint,
    pub function: ThinPtr<RawFunctionObject>,
    /// Length is `function.type_args.len()`.
    pub type_args: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(RealizedFunctionObject, entry) == 8);
const _: () = assert!(::core::mem::offset_of!(RealizedFunctionObject, function) == 16);
const _: () = assert!(tail_offset_of!(RealizedFunctionObject, type_args) == 24);

impl RealizedFunctionObject {
    pub const TYPE_ARGS_OFFSET: usize = tail_offset_of!(Self, type_args);

    /// Total 16-byte-aligned allocation size in bytes for `type_args` type arguments.
    #[inline]
    pub const fn alloc_size(type_args: usize) -> usize {
        align_up_16(
            Self::TYPE_ARGS_OFFSET + type_args * ::core::mem::size_of::<ThinPtr<TypeObject>>(),
        )
    }

    /// Returns a mutable pointer to type argument `0`.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`RealizedFunctionObject`].
    #[inline]
    #[expect(unsafe_code)]
    pub const unsafe fn type_args_ptr(ptr: *mut Self) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe { (&raw mut (*ptr).type_args).cast::<ThinPtr<TypeObject>>() }
    }

    /// Returns a mutable pointer to type argument `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, properly aligned [`RealizedFunctionObject`].
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn type_args_ptr_raw(ptr: *mut u8) -> *mut ThinPtr<TypeObject> {
        // SAFETY: caller's contract.
        unsafe {
            ptr.add(Self::TYPE_ARGS_OFFSET)
                .cast::<ThinPtr<TypeObject>>()
        }
    }
}

// SAFETY: the tail is the type arguments of the function.
#[expect(unsafe_code)]
unsafe impl ObjectTail for RealizedFunctionObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        // SAFETY: by the caller's contract the function is allocated.
        let function = unsafe { prefix.function.as_ref() };
        function.type_args.len()
    }
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct HostClosureObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    /// A stub that calls the host.
    pub entry: EntryPoint,
    /// TODO: host value handles
    pub handle: ThinArc<()>,
    pub return_ty: ThinPtr<TypeObject>,
    pub throws_ty: ThinPtr<TypeObject>,
    pub arity: u64,
    pub params: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(HostClosureObject, entry) == 8);

// SAFETY: the tail is the types of the parameters.
#[expect(unsafe_code)]
unsafe impl ObjectTail for HostClosureObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.arity
    }
}

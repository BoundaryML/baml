use std::ptr::NonNull;

use baml_type::TyTemplate;

use crate::{
    AbiSlot, CellObject, ClassObject, FnPtr, ImplRuleObject, InterfaceBound, InterfaceObject,
    LocalName, ObjectHeader, ObjectLayout, ObjectTail, PackageObject, SharedStr, TagEntry,
    ThinAccess, ThinArc, ThinPtr, TypeHead, TypeObject, Value, arena::ArenaList,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct CalleeLayout([u8; 6]);

impl CalleeLayout {
    pub const EMPTY: Self = Self([0; 6]);

    pub const fn new(raw: [u8; 6]) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> [u8; 6] {
        self.0
    }
}

/// The address of compiled code that a call jumps to (on wasm, a function
/// table index, which is never zero). Never a heap address, so the collector
/// leaves it alone. Stored in 8 bytes on every target via [`AbiSlot<FnPtr>`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct EntryPoint(AbiSlot<FnPtr>);

impl EntryPoint {
    /// # Safety
    ///
    /// `fn_ptr` must refer to a compiled entry point matching the calling
    /// convention of the callable object that holds it.
    #[expect(unsafe_code)]
    pub const unsafe fn from_fn_ptr(fn_ptr: FnPtr) -> Self {
        Self(AbiSlot::new(fn_ptr))
    }

    /// # Safety
    ///
    /// `ptr` must be the address of a compiled entry point matching the calling
    /// convention of the callable object that holds it.
    #[expect(unsafe_code)]
    pub const unsafe fn from_ptr(ptr: NonNull<u8>) -> Self {
        Self(AbiSlot::new(FnPtr::from_ptr(ptr)))
    }

    pub const fn as_fn_ptr(self) -> FnPtr {
        self.0.get()
    }

    pub const fn as_ptr(self) -> NonNull<u8> {
        self.0.get().as_ptr()
    }
}

/// Optional return & throws type metadata allocated in the owning [`PackageArena`](crate::PackageArena)
/// only when reflection metadata is materialized, keeping non-reflect binaries lean.
#[derive(crate::Bake)]
#[repr(C)]
pub struct FunctionSignatureMeta {
    pub ret_ty: TyTemplate<TypeHead>,
    pub throws_ty: TyTemplate<TypeHead>,
}

/// What a function is: one per function, whatever it is called with.
///
/// Every callable has its `entry` at offset 8 and is itself the closure word,
/// so one call sequence serves all of them.
#[derive(crate::Bake)]
#[bake(object_layout = RawFunction)]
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
    /// Optional return/throws signature metadata (`None` when reflection is unused).
    pub signature: Option<ThinPtr<FunctionSignatureMeta>>,
    /// Typed `@` tags attached to the declaration, in declaration order.
    pub tags: ArenaList<TagEntry>,
    /// How many variable cells a closure of it captures.
    pub capture_count: u32,
    /// Minimum number of bound type arguments required by the compiled body
    /// (`0` when the body reads no caller `TypeArgRef` slots).
    pub body_required_type_args: u16,
    /// A `macro function`. Code compiled at run time links to it, and reflection
    /// does not show it.
    pub is_macro: bool,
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
        signature: Option<ThinPtr<FunctionSignatureMeta>>,
        tags: ArenaList<TagEntry>,
        capture_count: u32,
        body_required_type_args: u16,
        is_macro: bool,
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
            signature,
            tags,
            capture_count,
            body_required_type_args,
            is_macro,
        }
    }
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct RawFunctionTypeParam {
    pub name: SharedStr,
    pub bounds: ArenaList<InterfaceBound>,
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct RawFunctionValueParam {
    pub name: SharedStr,
    /// If `true`, then `OmittedArg` may be passed here
    pub is_kwarg: bool,
    pub ty: TyTemplate<TypeHead>,
}

#[derive(crate::Bake)]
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
    InterfaceDefaultImplMethod {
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
    pub function: ThinPtr<RawFunctionObject>,
    /// Lazily assigned unique identity id (`0` = unassigned) for GC-stable default hashing.
    pub identity_id: ::core::sync::atomic::AtomicU64,
    /// `[generics ++ variable cells]`: `function.type_args.len()` type
    /// objects, then `function.capture_count` values that each point at a
    /// [`CellObject`].
    pub captures: [ClosureCapture],
}
#[derive(Clone, Copy)]
#[repr(C)]
pub union ClosureCapture {
    pub generic: ThinPtr<TypeObject>,
    pub cell: ThinPtr<CellObject>,
}
const _: () = assert!(::core::mem::offset_of!(ClosureObject, entry) == 8);
const _: () = assert!(::core::mem::offset_of!(ClosureObject, identity_id) == 24);

// The length of the tail of these three is read from their function, which
// may be gone when one of them is released. They own nothing, so releasing
// one never works that length out; a field that owned something would have
// it read from a function that is no longer there.
const _: () = assert!(!::core::mem::needs_drop::<ClosureObject>());
const _: () = assert!(!::core::mem::needs_drop::<BoundMethodObject>());
const _: () = assert!(!::core::mem::needs_drop::<RealizedFunctionObject>());

// SAFETY: the captures are the type arguments of the function, then its
// variable cells.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ClosureObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        // SAFETY: by the caller's contract the function is allocated.
        let function = unsafe { prefix.function.as_ref() };
        function.type_args.len() + u64::from(function.capture_count)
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

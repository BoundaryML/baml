use std::ptr::NonNull;

use baml_type::{ClosureKind, ParamOwnership, TyTemplate};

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
    /// Marker stored in byte 2 when bytes `0..=1` hold the bound type-arg count.
    pub const BOUND_TAS_TAG: u8 = 1;
    /// Byte 3 flags closures whose last captured cell holds a drop thunk.
    pub const DROP_THUNK_BYTE: usize = 3;
    pub const HAS_DROP_THUNK: u8 = 1;

    pub const fn new(raw: [u8; 6]) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> [u8; 6] {
        self.0
    }

    /// Encodes `bound` type arguments in bytes `0..=2` while preserving bytes `3..=5`
    /// (including [`Self::DROP_THUNK_BYTE`]).
    #[inline]
    #[must_use]
    pub const fn with_bound_tas(mut self, bound: usize) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let [lo, hi] = (if bound > u16::MAX as usize {
            u16::MAX
        } else {
            bound as u16
        })
        .to_le_bytes();
        self.0[0] = lo;
        self.0[1] = hi;
        self.0[2] = Self::BOUND_TAS_TAG;
        self
    }

    #[inline]
    pub const fn from_bound_tas(bound: usize) -> Self {
        Self::EMPTY.with_bound_tas(bound)
    }

    #[inline]
    pub const fn bound_tas(self) -> Option<usize> {
        if self.0[2] == Self::BOUND_TAS_TAG {
            Some(u16::from_le_bytes([self.0[0], self.0[1]]) as usize)
        } else {
            None
        }
    }

    #[inline]
    pub const fn has_drop_thunk(self) -> bool {
        self.0[Self::DROP_THUNK_BYTE] == Self::HAS_DROP_THUNK
    }

    #[inline]
    #[must_use]
    pub const fn with_drop_thunk(mut self) -> Self {
        self.0[Self::DROP_THUNK_BYTE] = Self::HAS_DROP_THUNK;
        self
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
    /// `ptr` must be the address of a compiled entry point matching the calling
    /// convention of the callable object that holds it.
    #[expect(unsafe_code)]
    pub const unsafe fn from_ptr(ptr: NonNull<u8>) -> Self {
        Self(AbiSlot::new(FnPtr::from_ptr(ptr)))
    }

    pub const fn as_ptr(self) -> NonNull<u8> {
        self.0.get().as_ptr()
    }
}

pub const CLOSURE_KIND_SHARED: u8 = 0;
pub const CLOSURE_KIND_MUT: u8 = 1;
pub const CLOSURE_KIND_ONCE: u8 = 2;

pub const PARAM_OWNERSHIP_LOOK: u8 = 0;
pub const PARAM_OWNERSHIP_MUT: u8 = 1;
pub const PARAM_OWNERSHIP_OWN: u8 = 2;
pub const PARAM_OWNERSHIP_LAST: u8 = 3;

#[inline]
pub const fn closure_kind_to_u8(kind: ClosureKind) -> u8 {
    match kind {
        ClosureKind::Shared => CLOSURE_KIND_SHARED,
        ClosureKind::Mut => CLOSURE_KIND_MUT,
        ClosureKind::Once => CLOSURE_KIND_ONCE,
    }
}

#[inline]
pub const fn closure_kind_from_u8(raw: u8) -> ClosureKind {
    match raw {
        CLOSURE_KIND_MUT => ClosureKind::Mut,
        CLOSURE_KIND_ONCE => ClosureKind::Once,
        _ => ClosureKind::Shared,
    }
}

#[inline]
pub const fn param_ownership_to_u8(ownership: ParamOwnership) -> u8 {
    match ownership {
        ParamOwnership::Look => PARAM_OWNERSHIP_LOOK,
        ParamOwnership::Mut => PARAM_OWNERSHIP_MUT,
        ParamOwnership::Own => PARAM_OWNERSHIP_OWN,
        ParamOwnership::Last => PARAM_OWNERSHIP_LAST,
    }
}

#[inline]
pub const fn param_ownership_from_u8(raw: u8) -> ParamOwnership {
    match raw {
        PARAM_OWNERSHIP_MUT => ParamOwnership::Mut,
        PARAM_OWNERSHIP_OWN => ParamOwnership::Own,
        PARAM_OWNERSHIP_LAST => ParamOwnership::Last,
        _ => ParamOwnership::Look,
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
    pub entry: EntryPoint,
    pub identity: FunctionIdentity,
    pub owner: ThinPtr<PackageObject>,
    pub namespace: Option<SharedStr>,
    pub docstring: Option<SharedStr>,
    pub type_args: ArenaList<RawFunctionTypeParam>,
    /// All positional args must come before all kwargs
    pub value_args: ArenaList<RawFunctionValueParam>,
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
    /// Callable capability (`0 = Shared`, `1 = Mut`, `2 = Once`).
    pub closure_kind: u8,
    /// `true` iff this function has a `lends` clause and cannot be called dynamically.
    pub has_lends: bool,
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
        closure_kind: u8,
        has_lends: bool,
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
            closure_kind,
            has_lends,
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
    /// Parameter ownership (`0 = Look`, `1 = Mut`, `2 = Own`, `3 = Last`).
    pub ownership: u8,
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
    Init,
    InitLet(LocalName),
    InitText,
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ClosureObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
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
    pub entry: EntryPoint,
    pub function: ThinPtr<RawFunctionObject>,
    pub receiver: Value,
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

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct RealizedFunctionObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    pub entry: EntryPoint,
    pub function: ThinPtr<RawFunctionObject>,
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
    pub entry: EntryPoint,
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

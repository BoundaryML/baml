use std::ptr::NonNull;

use baml_type::TyTemplate;

use crate::{
    AbiSlot, CellObject, ClassObject, FnPtr, ImplRuleObject, InterfaceBound, InterfaceObject,
    LocalName, ObjectHeader, ObjectLayout, ObjectTail, PackageObject, SharedStr, ThinAccess,
    ThinArc, ThinPtr, TypeHead, TypeObject, Value, arena::ArenaList,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct EntryPoint(AbiSlot<FnPtr>);

impl EntryPoint {
    #[expect(unsafe_code)]
    pub const unsafe fn from_fn_ptr(fn_ptr: FnPtr) -> Self {
        Self(AbiSlot::new(fn_ptr))
    }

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

#[derive(crate::Bake)]
#[repr(C)]
pub struct FunctionSignatureMeta {
    pub ret_ty: TyTemplate<TypeHead>,
    pub throws_ty: TyTemplate<TypeHead>,
}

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
    pub value_args: ArenaList<RawFunctionValueParam>,
    pub signature: Option<ThinPtr<FunctionSignatureMeta>>,
    pub capture_count: u32,
    pub body_required_type_args: u16,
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
        capture_count: u32,
        body_required_type_args: u16,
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
            capture_count,
            body_required_type_args,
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
    pub identity_id: ::core::sync::atomic::AtomicU64,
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

const _: () = assert!(!::core::mem::needs_drop::<ClosureObject>());
const _: () = assert!(!::core::mem::needs_drop::<BoundMethodObject>());
const _: () = assert!(!::core::mem::needs_drop::<RealizedFunctionObject>());

#[expect(unsafe_code)]
unsafe impl ObjectTail for ClosureObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        let function = unsafe { prefix.function.as_ref() };
        function.type_args.len() + u64::from(function.capture_count)
    }
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct BoundMethodObject {
    pub(crate) header: ObjectHeader,
    pub layout: CalleeLayout,
    pub entry: EntryPoint,
    pub function: ThinPtr<RawFunctionObject>,
    pub receiver: Value,
    pub type_args: [ThinPtr<TypeObject>],
}
const _: () = assert!(::core::mem::offset_of!(BoundMethodObject, entry) == 8);
const _: () = assert!(::core::mem::offset_of!(BoundMethodObject, receiver) == 32);

#[expect(unsafe_code)]
unsafe impl ObjectTail for BoundMethodObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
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

#[expect(unsafe_code)]
unsafe impl ObjectTail for RealizedFunctionObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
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

#[expect(unsafe_code)]
unsafe impl ObjectTail for HostClosureObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        prefix.arity
    }
}

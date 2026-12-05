use core::{ffi::c_void, ptr};

use baml_type::TyTemplate;
use bitflags::bitflags;

use crate::{
    ObjectHeader, ObjectLayout, ObjectTail, PackageObject, RawFunctionObject, SharedStr,
    ThinAccess, ThinPtr, TombstoneObject, TypeTag, Value, align_up_16, arena::ArenaMap,
};

/// Signature of a class cleanup hook called when an unreachable instance is reclaimed.
pub type CleanupFn = unsafe extern "C" fn(worker: *mut c_void, obj: *mut u8);

/// Signature of a custom BAML `FromJson` hook compiled for a class.
pub type FromJsonFn =
    unsafe extern "C" fn(worker: *mut c_void, json_hdr: usize, json_pay: usize, out: *mut Value);

/// Signature of a custom BAML `ToJson` hook compiled for a class.
pub type ToJsonFn =
    unsafe extern "C" fn(worker: *mut c_void, inst_hdr: usize, inst_pay: usize, out: *mut Value);

/// Signature of a custom BAML `Equals` hook compiled for a class or enum.
pub type EqFn = unsafe extern "C" fn(
    worker: *mut c_void,
    lhs_hdr: usize,
    lhs_pay: usize,
    rhs_hdr: usize,
    rhs_pay: usize,
    out: *mut Value,
);

/// Signature of a custom BAML `ToString` hook compiled for a class.
pub type ToStringFn =
    unsafe extern "C" fn(worker: *mut c_void, inst_hdr: usize, inst_pay: usize, out: *mut Value);

/// Optional compiled C-ABI hook function pointers attached to a [`ClassObject`].
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ClassHooks {
    pub from_json: Option<FromJsonFn>,
    pub to_json: Option<ToJsonFn>,
    pub eq: Option<EqFn>,
    pub to_string: Option<ToStringFn>,
    pub cleanup: Option<CleanupFn>,
}

#[derive(ThinAccess)]
#[repr(C, align(16))]
pub struct ClassObject {
    pub(crate) header: ObjectHeader,
    pub field_count: u16,
    /// TODO: do we need names/bounds at runtime?
    pub type_args: u16,
    pub kind: ClassKind,

    pub type_tag: TypeTag,
    pub name: SharedStr,
    /// The owning package, or `None` if this is an anonymous class.
    pub package: Option<ThinPtr<PackageObject>>,
    /// `None` if this is an anonymous class or if it is empty.
    ///
    /// For `pkg.path1.path2.MyClass` this is `"path1.path2"`
    pub namespace_path: Option<SharedStr>,
    /// While a `ClassObject` may live outside an arena,
    /// those that do (built via `reflect.Class` and friends) cannot have methods.
    ///
    /// At most `1<<32 - 1` methods
    pub methods: ArenaMap<SharedStr, ThinPtr<RawFunctionObject>>,
    /// Which method is its cleanup
    pub cleanup: Option<u32>,
    pub attrs: ClassAttributes,
    pub rust_payload: RustPayloadKind,
    /// Optional compiled C-ABI hooks (`from_json`, `to_json`, `eq`, `to_string`, `cleanup`).
    pub hooks: ClassHooks,
    /// Empty for rust type classes
    /// Of length [`ClassObject::field_count`]
    pub fields: [ClassField],
}

impl ClassObject {
    pub const FIELDS_OFFSET: usize = tail_offset_of!(Self, fields);

    /// Total number of 16-byte [`SharedValue`](crate::SharedValue) slots in an
    /// instance of this class (`type_args + field_count`).
    #[inline]
    pub const fn slot_count(&self) -> usize {
        self.type_args as usize + self.field_count as usize
    }

    /// Total 16-byte-aligned allocation size in bytes for a [`ClassObject`]
    /// with `field_count` trailing [`ClassField`]s.
    #[inline]
    pub const fn alloc_size(field_count: usize) -> usize {
        align_up_16(Self::FIELDS_OFFSET + field_count * ::core::mem::size_of::<ClassField>())
    }

    /// Returns a mutable pointer to trailing field `0` from a raw thin base pointer.
    ///
    /// # Safety
    ///
    /// `ptr` must point to a valid, 16-byte-aligned [`ClassObject`] allocation.
    #[inline]
    #[expect(unsafe_code, clippy::cast_ptr_alignment)]
    pub const unsafe fn fields_ptr_raw(ptr: *mut u8) -> *mut ClassField {
        // SAFETY: caller's contract.
        unsafe { ptr.add(Self::FIELDS_OFFSET).cast::<ClassField>() }
    }

    /// Initializes the prefix fields (everything before `fields`) of a
    /// freshly allocated [`ClassObject`].
    ///
    /// # Safety
    ///
    /// - `ptr` must point to a 16-byte-aligned allocation of at least
    ///   `Self::alloc_size(usize::from(field_count))` bytes with exclusive access.
    /// - The caller must initialize all `field_count` trailing [`ClassField`]s
    ///   before exposing a shared reference to the object.
    #[expect(unsafe_code, clippy::too_many_arguments, clippy::cast_ptr_alignment)]
    pub unsafe fn init_prefix(
        ptr: *mut u8,
        field_count: u16,
        type_args: u16,
        kind: ClassKind,
        type_tag: TypeTag,
        name: SharedStr,
        package: Option<ThinPtr<PackageObject>>,
        namespace_path: Option<SharedStr>,
        methods: ArenaMap<SharedStr, ThinPtr<RawFunctionObject>>,
        cleanup: Option<u32>,
        attrs: ClassAttributes,
        rust_payload: RustPayloadKind,
        hooks: ClassHooks,
    ) {
        let prefix = ptr::slice_from_raw_parts_mut(ptr.cast::<TombstoneObject>(), 0) as *mut Self;
        // SAFETY: caller's contract.
        unsafe {
            (&raw mut (*prefix).header).write(ObjectHeader::new(ObjectLayout::Class));
            (&raw mut (*prefix).field_count).write(field_count);
            (&raw mut (*prefix).type_args).write(type_args);
            (&raw mut (*prefix).kind).write(kind);
            (&raw mut (*prefix).type_tag).write(type_tag);
            (&raw mut (*prefix).name).write(name);
            (&raw mut (*prefix).package).write(package);
            (&raw mut (*prefix).namespace_path).write(namespace_path);
            (&raw mut (*prefix).methods).write(methods);
            (&raw mut (*prefix).cleanup).write(cleanup);
            (&raw mut (*prefix).attrs).write(attrs);
            (&raw mut (*prefix).rust_payload).write(rust_payload);
            (&raw mut (*prefix).hooks).write(hooks);
        }
    }
}

impl crate::Ref<'_, ClassObject> {
    /// Total number of 16-byte slots in an instance of this class (`type_args + field_count`).
    #[inline]
    pub fn slot_count(self) -> usize {
        usize::from(*self.type_args()) + usize::from(*self.field_count())
    }
}

#[repr(C)]
pub struct ClassField {
    pub name: SharedStr,
    pub ty: TyTemplate,
    pub docstring: Option<SharedStr>,
    pub attrs: ClassFieldAttributes,
}

#[derive(Default)]
#[repr(C)]
pub struct ClassFieldAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    pub skip: bool,
    /// `@stream.done`: while streaming, the field holds its default until its
    /// value is complete — an incomplete value is never surfaced.
    pub stream_done: bool,
    /// `@stream.must_exist`: the field has no default, so its class has no
    /// partial parse until the field is present.
    pub must_exist: bool,
    /// `@json.rename`: the field's JSON key, under every naming.
    pub json_rename: Option<SharedStr>,
    /// `@json.flatten`: the field holds every key no other field took, and
    /// writes them next to the other fields.
    pub json_flatten: bool,
    /// `@json.fallback`: the field holds the whole object, and is all its
    /// class writes.
    pub json_fallback: bool,
    /// `@@json.omit_nulls` on the class, and the field is optional: it is not
    /// written while it holds `null`.
    pub json_omit_null: bool,
    /// `@trace.redact`: telemetry records a redaction in place of the field's
    /// value.
    pub redact: bool,

    /// TODO
    pub other: (),
}

#[derive(Default)]
#[repr(C)]
pub struct ClassAttributes {
    pub description: Option<SharedStr>,
    pub alias: Option<SharedStr>,
    /// `@@stream.done`: while streaming, an instance is never surfaced until
    /// the whole object is complete.
    pub stream_done: bool,

    /// `@@trace.redact`: telemetry records a redaction in place of every
    /// instance of the class.
    pub redact: bool,
    /// TODO
    pub other: (),
}

// SAFETY: the tail is the fields.
#[expect(unsafe_code)]
unsafe impl ObjectTail for ClassObject {
    unsafe fn tail_len(prefix: &Self) -> u64 {
        u64::from(prefix.field_count)
    }
}

bitflags! {
    /// What a class object describes.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ClassKind: u16 {
        /// A class whose state is Rust's: an instance is a
        /// [`RustInstanceObject`](crate::RustInstanceObject).
        const RUST = 1 << 0;
        /// A class of `baml.panics`: what a handler that takes every error
        /// lets pass.
        const PANIC = 1 << 1;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum RustPayloadKind {
    #[default]
    None = 0,
    Todo,
}

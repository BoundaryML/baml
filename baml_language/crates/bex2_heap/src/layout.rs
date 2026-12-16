//! Alignment, unsized-object sizing, string reading, and open-world `TypeTag`
//! helpers built directly on `bex2_heap_types`.

use std::{
    mem::size_of,
    ptr::{self, NonNull},
};

use bex2_heap_types::{
    ArrayStorageObject, BigIntObject, BoundMethodObject, ClassField, ClassKind, ClassObject,
    ClosureCapture, ClosureObject, EnumObject, EnumVariantObject, HostClosureObject,
    ImplRuleObject, ImplRuleTableObject, InstanceObject, InterfaceMethod, InterfaceObject,
    MapEntriesObject, MapIndexObject, MapRecord, Object, ObjectLayout, RealizedFunctionObject,
    RustInstanceObject, SharedValue, SmallStringObject, StringObject, StringSliceObject,
    TAG_TRUNC_CLASS, TAG_TRUNC_ENUM, ThinPtr, TombstoneObject, TruncatedTypeTag, TupleObject,
    TupleSlot, TypeObject, TypeTag, Value,
};

/// Required alignment of every heap object and [`Value`] (16 bytes).
pub const VALUE_ALIGN: usize = 16;

/// Byte size of a pointer slot in every pinned layout. A pointer-sized field
/// is an 8-byte [`bex2_heap_types::AbiSlot`] newtype, so this is 8 on wasm32 as well as on
/// 64-bit targets.
pub const WORD_SIZE: usize = 8;

/// Rounds `n` up to the next multiple of [`VALUE_ALIGN`] (16), panicking on overflow.
#[inline]
pub const fn align_up_16(n: usize) -> usize {
    match checked_align_up_16(n) {
        Some(aligned) => aligned,
        None => panic!("align_up_16 size overflow"),
    }
}

/// Checked version of [`align_up_16`], returning `None` on overflow.
#[inline]
pub const fn checked_align_up_16(n: usize) -> Option<usize> {
    match n.checked_add(VALUE_ALIGN - 1) {
        Some(sum) => Some(sum & !(VALUE_ALIGN - 1)),
        None => None,
    }
}

/// Computes the byte offset of an unsized tail field `$field` inside a
/// 16-byte-aligned `bex2_heap_types` object `$ty` using a zero-length wide
/// pointer into a local scratch buffer.
macro_rules! tail_offset_of {
    ($ty:ty, $field:ident) => {{
        #[repr(C, align(16))]
        struct Scratch([u8; 256]);
        let scratch = Scratch([0; 256]);
        let base = &raw const scratch;
        #[allow(clippy::ptr_as_ptr)]
        let wide = ptr::slice_from_raw_parts(base.cast::<TombstoneObject>(), 0) as *const $ty;
        // SAFETY: only the address of the tail field is computed; the prefix of
        // every heap object fits well inside 256 bytes.
        unsafe {
            (&raw const (*wide).$field)
                .cast::<u8>()
                .offset_from_unsigned(base.cast::<u8>())
        }
    }};
}

/// Computes the checked 16-byte-aligned allocation size for an unsized object
/// with `tail_offset`, `elem_size * len`, and optional `after_tail_bytes`.
#[inline]
const fn checked_unsized_size(
    tail_offset: usize,
    elem_size: usize,
    len: usize,
    after_tail_bytes: usize,
) -> Option<usize> {
    let Some(tail_bytes) = len.checked_mul(elem_size) else {
        return None;
    };
    let Some(sum) = tail_offset.checked_add(tail_bytes) else {
        return None;
    };
    let Some(total) = sum.checked_add(after_tail_bytes) else {
        return None;
    };
    checked_align_up_16(total)
}

/// Byte offset of `InstanceObject::slots`.
pub const INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(InstanceObject, slots);
/// Byte offset of `RustInstanceObject::slots`.
pub const RUST_INSTANCE_SLOTS_OFFSET: usize = tail_offset_of!(RustInstanceObject, slots);
/// Byte offset of `ArrayStorageObject::data`.
pub const ARRAY_STORAGE_DATA_OFFSET: usize = ArrayStorageObject::DATA_OFFSET;
/// Byte offset of `MapEntriesObject::records`.
pub const MAP_ENTRIES_RECORDS_OFFSET: usize = tail_offset_of!(MapEntriesObject, records);
/// Byte offset of `MapIndexObject::slots`.
pub const MAP_INDEX_SLOTS_OFFSET: usize = tail_offset_of!(MapIndexObject, slots);
/// Byte offset of `BigIntObject::limbs`.
pub const BIGINT_LIMBS_OFFSET: usize = tail_offset_of!(BigIntObject, limbs);
/// Byte offset of `TupleObject::data`.
pub const TUPLE_DATA_OFFSET: usize = tail_offset_of!(TupleObject, data);
/// Byte offset of `ClosureObject::captures`.
pub const CLOSURE_CAPTURES_OFFSET: usize = tail_offset_of!(ClosureObject, captures);
/// Byte offset of `BoundMethodObject::type_args`.
pub const BOUND_METHOD_TYPE_ARGS_OFFSET: usize = tail_offset_of!(BoundMethodObject, type_args);
/// Byte offset of `RealizedFunctionObject::type_args`.
pub const REALIZED_FUNCTION_TYPE_ARGS_OFFSET: usize =
    tail_offset_of!(RealizedFunctionObject, type_args);
/// Byte offset of `HostClosureObject::params`.
pub const HOST_CLOSURE_PARAMS_OFFSET: usize = tail_offset_of!(HostClosureObject, params);
/// Byte offset of `ClassObject::fields`.
pub const CLASS_FIELDS_OFFSET: usize = tail_offset_of!(ClassObject, fields);
/// Byte offset of `EnumObject::variants`.
pub const ENUM_VARIANTS_OFFSET: usize = tail_offset_of!(EnumObject, variants);
/// Byte offset of `InterfaceObject::methods`.
pub const INTERFACE_METHODS_OFFSET: usize = tail_offset_of!(InterfaceObject, methods);
/// Byte offset of `ImplRuleTableObject::rules`.
pub const IMPL_RULE_TABLE_RULES_OFFSET: usize = tail_offset_of!(ImplRuleTableObject, rules);

/// Exact 16-byte-aligned byte size of an [`InstanceObject`] with `slot_count` slots.
#[inline]
pub const fn instance_alloc_size(slot_count: usize) -> usize {
    match checked_unsized_size(
        INSTANCE_SLOTS_OFFSET,
        size_of::<SharedValue>(),
        slot_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("InstanceObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`RustInstanceObject`] with `type_args` slots.
#[inline]
pub const fn rust_instance_alloc_size(type_args: usize) -> usize {
    match checked_unsized_size(
        RUST_INSTANCE_SLOTS_OFFSET,
        size_of::<ThinPtr<TypeObject>>(),
        type_args,
        0,
    ) {
        Some(n) => n,
        None => panic!("RustInstanceObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of an [`ArrayStorageObject`] with `capacity` elements.
#[inline]
pub const fn array_storage_alloc_size(capacity: usize) -> usize {
    match ArrayStorageObject::alloc_size(capacity) {
        Some(n) => match checked_align_up_16(n) {
            Some(aligned) => aligned,
            None => panic!("ArrayStorageObject allocation size overflow"),
        },
        None => panic!("ArrayStorageObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`MapEntriesObject`] with `capacity`
/// records plus `capacity` trailing `u32` hashes.
#[inline]
pub const fn map_entries_alloc_size(capacity: usize) -> usize {
    let Some(hashes_bytes) = capacity.checked_mul(size_of::<u32>()) else {
        panic!("MapEntriesObject hash array size overflow");
    };
    match checked_unsized_size(
        MAP_ENTRIES_RECORDS_OFFSET,
        size_of::<MapRecord>(),
        capacity,
        hashes_bytes,
    ) {
        Some(n) => n,
        None => panic!("MapEntriesObject allocation size overflow"),
    }
}

/// Byte offset of the trailing `[u32; capacity]` hash array inside a [`MapEntriesObject`].
#[inline]
pub const fn map_entries_hashes_offset(capacity: usize) -> usize {
    match capacity.checked_mul(size_of::<MapRecord>()) {
        Some(records_bytes) => match MAP_ENTRIES_RECORDS_OFFSET.checked_add(records_bytes) {
            Some(off) => off,
            None => panic!("MapEntriesObject hashes offset overflow"),
        },
        None => panic!("MapEntriesObject hashes offset overflow"),
    }
}

/// Returns a raw pointer to the trailing `[u32; capacity]` hash array of `entries`.
///
/// # Safety
/// `entries` must point to a valid, live [`MapEntriesObject`].
#[inline]
pub unsafe fn map_entries_hashes_ptr(entries: ThinPtr<MapEntriesObject>) -> *mut u32 {
    let cap = usize::try_from(unsafe { *entries.as_ref().capacity() })
        .unwrap_or_else(|_| unreachable!("map capacity fits in usize"));
    let offset = map_entries_hashes_offset(cap);
    unsafe {
        entries
            .addr()
            .as_ptr()
            .cast::<u8>()
            .add(offset)
            .cast::<u32>()
    }
}

/// Exact 16-byte-aligned byte size of a [`MapIndexObject`] with `slot_count` slots.
#[inline]
pub const fn map_index_alloc_size(slot_count: usize) -> usize {
    match checked_unsized_size(MAP_INDEX_SLOTS_OFFSET, size_of::<u64>(), slot_count, 0) {
        Some(n) => n,
        None => panic!("MapIndexObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`BigIntObject`] with `limb_count` limbs.
#[inline]
pub const fn bigint_alloc_size(limb_count: usize) -> usize {
    match checked_unsized_size(BIGINT_LIMBS_OFFSET, size_of::<u64>(), limb_count, 0) {
        Some(n) => n,
        None => panic!("BigIntObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`TupleObject`] with `len` slots.
#[inline]
pub const fn tuple_alloc_size(len: usize) -> usize {
    match checked_unsized_size(TUPLE_DATA_OFFSET, size_of::<TupleSlot>(), len, 0) {
        Some(n) => n,
        None => panic!("TupleObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`ClosureObject`] with `capture_count`
/// 8-byte [`ClosureCapture`] slots (generics + variable cells).
#[inline]
pub const fn closure_alloc_size(capture_count: usize) -> usize {
    match checked_unsized_size(
        CLOSURE_CAPTURES_OFFSET,
        size_of::<ClosureCapture>(),
        capture_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("ClosureObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`BoundMethodObject`] with `type_arg_count` type args.
#[inline]
pub const fn bound_method_alloc_size(type_arg_count: usize) -> usize {
    match checked_unsized_size(
        BOUND_METHOD_TYPE_ARGS_OFFSET,
        size_of::<ThinPtr<TypeObject>>(),
        type_arg_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("BoundMethodObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`RealizedFunctionObject`] with `type_arg_count` type args.
#[inline]
pub const fn realized_function_alloc_size(type_arg_count: usize) -> usize {
    match checked_unsized_size(
        REALIZED_FUNCTION_TYPE_ARGS_OFFSET,
        size_of::<ThinPtr<TypeObject>>(),
        type_arg_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("RealizedFunctionObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`HostClosureObject`] with `arity` parameter types.
#[inline]
pub const fn host_closure_alloc_size(arity: usize) -> usize {
    match checked_unsized_size(
        HOST_CLOSURE_PARAMS_OFFSET,
        size_of::<ThinPtr<TypeObject>>(),
        arity,
        0,
    ) {
        Some(n) => n,
        None => panic!("HostClosureObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of a [`ClassObject`] with `field_count` fields.
#[inline]
pub const fn class_alloc_size(field_count: usize) -> usize {
    match checked_unsized_size(CLASS_FIELDS_OFFSET, size_of::<ClassField>(), field_count, 0) {
        Some(n) => n,
        None => panic!("ClassObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of an [`EnumObject`] with `variant_count` variants.
#[inline]
pub const fn enum_alloc_size(variant_count: usize) -> usize {
    match checked_unsized_size(
        ENUM_VARIANTS_OFFSET,
        size_of::<ThinPtr<EnumVariantObject>>(),
        variant_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("EnumObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of an [`InterfaceObject`] with `method_count` methods.
#[inline]
pub const fn interface_alloc_size(method_count: usize) -> usize {
    match checked_unsized_size(
        INTERFACE_METHODS_OFFSET,
        size_of::<InterfaceMethod>(),
        method_count,
        0,
    ) {
        Some(n) => n,
        None => panic!("InterfaceObject allocation size overflow"),
    }
}

/// Exact 16-byte-aligned byte size of an [`ImplRuleTableObject`] with `len` rules.
#[inline]
pub const fn impl_rule_table_alloc_size(len: usize) -> usize {
    match checked_unsized_size(
        IMPL_RULE_TABLE_RULES_OFFSET,
        size_of::<ThinPtr<ImplRuleObject>>(),
        len,
        0,
    ) {
        Some(n) => n,
        None => panic!("ImplRuleTableObject allocation size overflow"),
    }
}

// ============================================================================
// Open-World TypeTag Truncation & Value Helpers
// ============================================================================

/// Truncates a class [`TypeTag`] into a 32-bit [`TruncatedTypeTag`] suitable for
/// a `ValueHeader`, falling back to [`TAG_TRUNC_CLASS`] when the full 64-bit
/// tag exceeds `u32::MAX`.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn truncate_class_tag(tag: TypeTag) -> TruncatedTypeTag {
    let raw = tag.raw();
    if raw <= u32::MAX as u64 {
        TruncatedTypeTag::from_raw(raw as u32)
    } else {
        TruncatedTypeTag::from_raw(TAG_TRUNC_CLASS.raw() as u32)
    }
}

/// Truncates an enum [`TypeTag`] into a 32-bit [`TruncatedTypeTag`] suitable for
/// a `ValueHeader`, falling back to [`TAG_TRUNC_ENUM`] when the full 64-bit
/// tag exceeds `u32::MAX`.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn truncate_enum_tag(tag: TypeTag) -> TruncatedTypeTag {
    let raw = tag.raw();
    if raw <= u32::MAX as u64 {
        TruncatedTypeTag::from_raw(raw as u32)
    } else {
        TruncatedTypeTag::from_raw(TAG_TRUNC_ENUM.raw() as u32)
    }
}

/// Wraps a live [`InstanceObject`] pointer into a tagged [`Value`], applying
/// [`truncate_class_tag`] and setting `IS_PANIC` when its class has [`ClassKind::PANIC`].
///
/// # Safety
/// `inst` and its `class` must point to live, initialized objects.
#[inline]
pub unsafe fn instance_to_value(inst: ThinPtr<InstanceObject>) -> Value {
    let inst_ref = unsafe { inst.as_ref() };
    let tag = truncate_class_tag(*inst_ref.type_tag());
    let is_panic = unsafe { inst_ref.class().as_ref().kind().contains(ClassKind::PANIC) };
    let val = unsafe { Value::object(tag, inst.cast::<Object>()) };
    if is_panic { val.with_panic() } else { val }
}

/// Wraps a live [`RustInstanceObject`] pointer into a tagged [`Value`], applying
/// [`truncate_class_tag`] and setting `IS_PANIC` when its class has [`ClassKind::PANIC`].
///
/// # Safety
/// `inst` and its `class` must point to live, initialized objects.
#[inline]
pub unsafe fn rust_instance_to_value(inst: ThinPtr<RustInstanceObject>) -> Value {
    let inst_ref = unsafe { inst.as_ref() };
    let tag = truncate_class_tag(*inst_ref.type_tag());
    let is_panic = unsafe { inst_ref.class().as_ref().kind().contains(ClassKind::PANIC) };
    let val = unsafe { Value::object(tag, inst.cast::<Object>()) };
    if is_panic { val.with_panic() } else { val }
}

// ============================================================================
// String Object Readers (layout-dispatched, open-world tag independent)
// ============================================================================

/// Reads the UTF-8 string slice from any string heap object (`SmallString`,
/// `String`, or `StringSlice`), returning `None` for non-string layouts.
///
/// # Safety
/// `obj` must point to a live, initialized heap object valid for lifetime `'a`.
#[inline]
pub unsafe fn read_string_object_str<'a>(obj: ThinPtr<Object>) -> Option<&'a str> {
    let obj_ref = unsafe { obj.as_ref() };
    match obj_ref.layout() {
        ObjectLayout::SmallString => {
            let s: &'a SmallStringObject =
                unsafe { &*obj.addr().cast::<SmallStringObject>().as_ptr() };
            let len = usize::from(s.len).min(SmallStringObject::MAX_LEN);
            let bytes = &s.text[..len];
            // SAFETY: `SmallStringObject::new` only writes valid UTF-8.
            Some(unsafe { std::str::from_utf8_unchecked(bytes) })
        }
        ObjectLayout::String => {
            let s: &'a StringObject = unsafe { &*obj.addr().cast::<StringObject>().as_ptr() };
            Some(s.text.as_deref().unwrap_or(""))
        }
        ObjectLayout::StringSlice => {
            let ss: &'a StringSliceObject =
                unsafe { &*obj.addr().cast::<StringSliceObject>().as_ptr() };
            let full = ss.text.as_deref().unwrap_or("");
            let start = ss.offset as usize;
            let end = start.saturating_add(ss.byte_len as usize);
            full.get(start..end)
        }
        _ => None,
    }
}

/// Reads the UTF-8 string slice from any [`Value`] whose payload points to a
/// `SmallString`, `String`, or `StringSlice` object.
///
/// # Safety
/// If `val.is_object()`, its payload must point to a live heap object valid for `'a`.
#[inline]
pub unsafe fn read_string_str<'a>(val: Value) -> Option<&'a str> {
    let obj = val.as_ptr()?;
    unsafe { read_string_object_str(obj) }
}

/// Reads the raw UTF-8 byte slice from any string [`Value`].
///
/// # Safety
/// As for [`read_string_str`].
#[inline]
pub unsafe fn read_string_bytes<'a>(val: Value) -> Option<&'a [u8]> {
    unsafe { read_string_str(val) }.map(str::as_bytes)
}

/// Constructs a zero-length wide pointer `*mut $ty` to an unsized
/// `bex2_heap_types` struct at `$raw` for initializing or forwarding prefix fields.
macro_rules! prefix_mut {
    ($raw:expr, $ty:ty) => {{
        #[allow(clippy::ptr_as_ptr)]
        {
            ::core::ptr::slice_from_raw_parts_mut(
                ($raw).cast::<::bex2_heap_types::TombstoneObject>(),
                0,
            ) as *mut $ty
        }
    }};
}
pub(crate) use prefix_mut;

/// Converts a raw non-null heap pointer into `ThinPtr<T>`.
///
/// # Safety
/// `raw` must be non-null and point to an initialized `T`.
#[inline]
pub(crate) unsafe fn thin_from_raw<T: ?Sized>(raw: *mut u8) -> ThinPtr<T> {
    unsafe { ThinPtr::from_addr(NonNull::new_unchecked(raw.cast())) }
}

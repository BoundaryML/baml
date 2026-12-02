//! Clean-room ABI definitions for the BAML Cranelift AOT runtime.
//!
//! This crate is a pure `#![no_std]` leaf crate with zero workspace
//! dependencies. Both the Cranelift code generator and `baml_runtime` share
//! these exact `#[repr(C)]` value tags, object layouts, field offsets,
//! mutator prefix offsets, and export/dispatch table structures.

#![no_std]
#![allow(unsafe_code, clippy::pub_underscore_fields)]

pub mod exports;
pub mod layout;
pub mod object;
pub mod value;

pub use exports::{
    EXPORT_TABLE_SYMBOL, EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedGlobal,
    ExportedParam, ExportedType, GLOBAL_COUNT_SYMBOL, PACK_DISPATCH_SYMBOL, PACK_MODE_LIBRARY,
    PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PROGRAM_INIT_SYMBOL, PackDispatch, PackTarget,
    ProgramInitFn, STACK_MAPS_SYMBOL, TrampolineFn, UNWIND_TABLE_SYMBOL, UnwindEntry, UnwindTable,
};
pub use object::{
    AnchorSegment, ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject, BytesObject,
    BytesStorageObject, CellObject, ClassObject, CleanupFn, ClosureObject, EnumObject,
    EnumVariantObject, EqFn, FieldDesc, FromJsonFn, FutureObject, HostClosureObject, ImplRuleDesc,
    InstanceObject, InterfaceObject, MapEntriesObject, MapEntry, MapIndexObject, MapObject,
    MutatorHeader, Object, OwnedObject, PackageObject, PlainObject, RawFunctionObject,
    RealizedFunctionObject, RustInstanceObject, StringObject, StringSliceObject, ToJsonFn,
    ToStringFn, TupleObject, TypeKind, TypeObject, align_up_16, checked_align_up_16,
};
pub use value::{
    DYNAMIC_BIT, FORWARDED_BIT, HEADER_CALLABLE_TAG_MASK, HEADER_PAYLOAD_BITS, HEADER_PAYLOAD_MASK,
    HEADER_PAYLOAD_SHIFT, ObjectHeader, PANIC_BIT, SLICE_MARK_BIT, THROWN_BIT, TYPE_ID_MASK,
    VALUE_ALIGN, VALUE_SIZE, Value, ValueHeader, ValuePayload, WORD_SIZE, atomic_cas_value,
    atomic_load_value, atomic_load_value_relaxed, atomic_store_value, atomic_store_value_pub,
    fnv1a_27, tag,
};

#[cfg(test)]
mod tests {
    use core::mem::{align_of, size_of};

    use super::*;

    #[test]
    fn value_constructors_and_accessors() {
        let null_val = Value::null();
        assert!(null_val.is_null());
        assert!(!null_val.is_heap_ptr());
        assert_eq!(null_val.type_id(), tag::NULL);
        assert_eq!(null_val.payload.0, 0);

        let omitted_val = Value::omitted();
        assert!(omitted_val.is_omitted());
        assert!(!omitted_val.is_heap_ptr());
        assert_eq!(omitted_val.type_id(), tag::OMITTED);

        let b_true = Value::bool(true);
        let b_false = Value::bool(false);
        assert_eq!(b_true.as_bool(), Some(true));
        assert_eq!(b_false.as_bool(), Some(false));
        assert_eq!(b_true.as_int(), None);

        let int_val = Value::int(-42);
        assert_eq!(int_val.as_int(), Some(-42));
        assert_eq!(int_val.as_float(), None);
        assert!(!int_val.is_heap_ptr());

        let float_val = Value::float(3.25);
        assert_eq!(float_val.as_float(), Some(3.25));
        assert_eq!(float_val.as_int(), None);

        let mut dummy: u128 = 0;
        let ptr = (&raw mut dummy).cast::<u8>();
        let str_val = Value::ptr(tag::STRING, ptr);
        assert!(str_val.is_heap_ptr());
        assert!(str_val.is_string());
        assert_eq!(str_val.as_ptr(), Some(ptr));
    }

    #[test]
    fn header_bit_packing() {
        let h = ObjectHeader::with_payload(tag::STRING, 0x05AA_55AA)
            .with_slice_mark()
            .with_panic();
        assert_eq!(h.type_id(), tag::STRING);
        assert_eq!(h.payload_27(), 0x05AA_55AA);
        assert!(h.is_slice_marked());
        assert!(h.is_panic());
        assert!(!h.is_forwarded());

        // Non-callable value tags strip the 27-bit payload and flag bits.
        let vtag = h.to_value_header();
        assert_eq!(vtag.0, tag::STRING as usize);

        // Callable value tags preserve bits 32..58 (call layout id).
        let ch = ObjectHeader::with_payload(tag::CLOSURE, 777).with_panic();
        let ctag = ch.to_value_header();
        assert_eq!(ctag.type_id(), tag::CLOSURE);
        assert_eq!(ctag.payload_27(), 777);
        assert_eq!(ctag.0 & PANIC_BIT, 0);

        // Forwarding header round-trip.
        let addr = 0x0000_7FFF_1234_5670usize;
        let fwd = ObjectHeader::forwarded(addr);
        assert!(fwd.is_forwarded());
        assert_eq!(fwd.forwarding_addr(), addr);

        // Clearing slice mark preserves everything else.
        let unmarked = h.without_slice_mark();
        assert!(!unmarked.is_slice_marked());
        assert_eq!(unmarked.type_id(), tag::STRING);
        assert_eq!(unmarked.payload_27(), 0x05AA_55AA);
        assert!(unmarked.is_panic());
    }

    #[test]
    fn tag_classification_invariants() {
        assert!(!tag::is_heap_tag(tag::NULL));
        assert!(!tag::is_heap_tag(tag::BOOL));
        assert!(!tag::is_heap_tag(tag::INT));
        assert!(!tag::is_heap_tag(tag::FLOAT));
        assert!(!tag::is_heap_tag(tag::OMITTED));

        for id in tag::FIRST_HEAP_TAG..tag::TAGS_END {
            assert!(tag::is_heap_tag(id));
        }
        assert!(!tag::is_heap_tag(tag::TAGS_END));

        assert!(tag::is_string_tag(tag::STRING));
        assert!(tag::is_string_tag(tag::STRING_SLICE));
        assert!(!tag::is_string_tag(tag::INSTANCE));
    }

    #[test]
    fn object_sizes_and_alignment() {
        assert_eq!(size_of::<Value>(), 16);
        assert_eq!(align_of::<Value>(), 16);
        assert_eq!(align_of::<InstanceObject>(), 16);
        assert_eq!(align_of::<ClassObject>(), 16);
        assert_eq!(align_of::<EnumVariantObject>(), 16);
        assert_eq!(align_of::<StringObject>(), 16);
        assert_eq!(align_of::<StringSliceObject>(), 16);
        assert_eq!(align_of::<ArrayObject>(), 16);
        assert_eq!(align_of::<ArrayStorageObject>(), 16);
        assert_eq!(align_of::<MapObject>(), 16);
        assert_eq!(align_of::<MapEntriesObject>(), 16);
        assert_eq!(align_of::<MapIndexObject>(), 16);
        assert_eq!(align_of::<BytesObject>(), 16);
        assert_eq!(align_of::<BytesStorageObject>(), 16);
        assert_eq!(align_of::<CellObject>(), 16);
        assert_eq!(align_of::<TupleObject>(), 16);
        assert_eq!(align_of::<ClosureObject>(), 16);
        assert_eq!(align_of::<BoundMethodObject>(), 16);
        assert_eq!(align_of::<RawFunctionObject>(), 16);
        assert_eq!(align_of::<InterfaceObject>(), 16);
        assert_eq!(align_of::<TypeObject>(), 16);
        assert_eq!(align_of::<FutureObject>(), 16);
        assert_eq!(align_of::<MutatorHeader>(), 16);

        assert_eq!(InstanceObject::alloc_size(3), 64);
        assert_eq!(StringObject::alloc_size(0), 16);
        assert_eq!(StringObject::alloc_size(1), 32);
        assert_eq!(StringObject::alloc_size(16), 32);
        assert_eq!(StringObject::alloc_size(17), 48);
        assert_eq!(ArrayStorageObject::alloc_size(4), 80);
        assert_eq!(MapEntriesObject::alloc_size(2), 112);
        assert_eq!(MapIndexObject::alloc_size(8), 48);
        assert_eq!(TupleObject::alloc_size(2), 48);
        assert_eq!(ClosureObject::alloc_size(2), 64);
    }

    #[test]
    fn mutator_and_export_offsets() {
        assert_eq!(size_of::<AnchorSegment>(), 40);
        assert_eq!(align_of::<AnchorSegment>(), 8);
        assert_eq!(layout::ANCHOR_SEGMENT_PREV_OFFSET, 0);
        assert_eq!(layout::ANCHOR_SEGMENT_STOP_FP_OFFSET, 8);
        assert_eq!(layout::ANCHOR_SEGMENT_SP_OFFSET, 16);
        assert_eq!(layout::ANCHOR_SEGMENT_PC_OFFSET, 24);
        assert_eq!(layout::ANCHOR_SEGMENT_FP_OFFSET, 32);

        assert_eq!(layout::MUTATOR_ALLOC_PTR_OFFSET, 0);
        assert_eq!(layout::MUTATOR_ALLOC_LIMIT_OFFSET, 8);
        assert_eq!(layout::MUTATOR_STACK_LIMIT_OFFSET, 16);
        assert_eq!(layout::MUTATOR_ANCHOR_HEAD_OFFSET, 24);
        assert_eq!(layout::MUTATOR_GLOBALS_PTR_OFFSET, 32);
        assert_eq!(layout::MUTATOR_GLOBALS_LEN_OFFSET, 40);
        assert_eq!(layout::MUTATOR_THROWN_VALUE_OFFSET, 48);
        assert_eq!(layout::MUTATOR_THROWN_CONTEXT_OFFSET, 64);
        assert_eq!(layout::MUTATOR_HAS_EXCEPTION_OFFSET, 80);
        assert_eq!(layout::MUTATOR_HEADER_SIZE, 96);

        assert_eq!(exports::EXPORT_TABLE_VERSION_OFFSET, 0);
        assert_eq!(exports::PACK_DISPATCH_MODE_OFFSET, 0);
        assert_eq!(exports::EXPORT_TABLE_SYMBOL, "baml_export_table");
        assert_eq!(exports::PACK_DISPATCH_SYMBOL, "baml_pack_dispatch");
        assert_eq!(exports::STACK_MAPS_SYMBOL, "baml_stack_maps");
        assert_eq!(exports::UNWIND_TABLE_SYMBOL, "baml_unwind_table");
        assert_eq!(exports::PROGRAM_INIT_SYMBOL, "baml_program_init");
        assert_eq!(exports::GLOBAL_COUNT_SYMBOL, "baml_global_count");
    }

    #[test]
    fn value_u128_roundtrip_and_byte_layout() {
        let header: usize = 0x0123_4567_89AB_CDEF;
        let payload: usize = 0xFEDC_BA98_7654_3210;
        let val = Value::from_parts(header, payload);

        let raw = val.to_u128();
        assert_eq!(
            raw,
            (header as u128) | ((payload as u128) << 64),
            "header must occupy bits 0..64 and payload bits 64..128"
        );
        assert_eq!(Value::from_u128(raw), val);

        // Verify exact byte-for-byte correspondence with `#[repr(C, align(16))] Value`.
        let val_bytes: [u8; 16] = unsafe { core::mem::transmute(val) };
        let u128_bytes: [u8; 16] = raw.to_le_bytes();
        assert_eq!(val_bytes, u128_bytes);
        assert_eq!(&val_bytes[0..8], &header.to_le_bytes());
        assert_eq!(&val_bytes[8..16], &payload.to_le_bytes());

        // Also check common constructors.
        for sample in [
            Value::NULL,
            Value::OMITTED,
            Value::bool(true),
            Value::int(-123_456_789),
            Value::float(core::f64::consts::PI),
        ] {
            assert_eq!(Value::from_u128(sample.to_u128()), sample);
        }
    }

    #[test]
    fn atomic_value_load_store_and_cas() {
        let mut slot = Value::NULL;
        let ptr = &raw mut slot;

        let loaded0 = unsafe { atomic_load_value(ptr) };
        assert_eq!(loaded0, Value::NULL);

        let v1 = Value::int(0x1122_3344_5566_7788);
        unsafe { atomic_store_value(ptr, v1) };
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        let v2 = Value::from_parts(0x0000_0005_0000_0011, 0x0000_7FFF_DEAD_BEE0);
        // CAS mismatch (wrong header)
        let wrong_hdr = Value::from_parts(tag::FLOAT as usize, v1.payload.0);
        assert_eq!(unsafe { atomic_cas_value(ptr, wrong_hdr, v2) }, Err(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        // CAS mismatch (wrong payload)
        let wrong_pay = Value::int(0x1122_3344_5566_7789);
        assert_eq!(unsafe { atomic_cas_value(ptr, wrong_pay, v2) }, Err(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        // CAS success
        assert_eq!(unsafe { atomic_cas_value(ptr, v1, v2) }, Ok(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v2);

        // Subsequent CAS with stale expected fails with v2.
        assert_eq!(unsafe { atomic_cas_value(ptr, v1, Value::NULL) }, Err(v2));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v2);

        // CAS back to NULL succeeds.
        assert_eq!(unsafe { atomic_cas_value(ptr, v2, Value::NULL) }, Ok(v2));
        assert_eq!(unsafe { atomic_load_value(ptr) }, Value::NULL);

        // Relaxed load & publication-safe store roundtrip.
        unsafe { atomic_store_value_pub(ptr, v1) };
        assert_eq!(unsafe { atomic_load_value_relaxed(ptr) }, v1);
        unsafe { atomic_store_value_pub(ptr, v2) };
        assert_eq!(unsafe { atomic_load_value_relaxed(ptr) }, v2);
        unsafe { atomic_store_value_pub(ptr, Value::NULL) };
        assert_eq!(unsafe { atomic_load_value_relaxed(ptr) }, Value::NULL);
    }
}

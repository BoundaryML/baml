//! Clean-room `#![no_std]` ABI and heap object definitions for the `bex2_*` AOT runtime.
//!
//! This crate has zero workspace dependencies. Both `baml_cranelift` and the
//! `bex2_*` runtime crates share these exact `#[repr(C)]` value tags, object
//! layouts, pinned `OSWorkerHeader` offsets, and export/dispatch tables.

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
    CellObject, ClassObject, CleanupFn, ClosureObject, EnumObject, EnumVariantObject,
    ExternalStringObject, FieldDesc, FromJsonFn, FutureObject, HostClosureObject, ImplRuleDesc,
    InstanceObject, InterfaceObject, MapEntriesObject, MapEntry, MapIndexObject, MapObject,
    OSWorkerHeader, Object, OwnedObject, PackageObject, PlainObject, RawFunctionObject,
    RealizedFunctionObject, RustInstanceObject, StringObject, StringSliceObject, ToJsonFn,
    ToStringFn, TupleObject, TypeKind, TypeObject, align_up_16, checked_align_up_16,
};
pub use value::{
    DYNAMIC_BIT, FORWARDED_BIT, HEADER_CALLABLE_TAG_MASK, HEADER_PAYLOAD_BITS, HEADER_PAYLOAD_MASK,
    HEADER_PAYLOAD_SHIFT, LOCK_BIT, ObjectHeader, PANIC_BIT, SEQLOCK_VERSION_BITS,
    SEQLOCK_VERSION_MASK, SEQLOCK_VERSION_SHIFT, SLICE_MARK_BIT, THROWN_BIT, TYPE_ID_MASK,
    VALUE_ALIGN, VALUE_SIZE, Value, ValueHeader, ValuePayload, WORD_SIZE, atomic_cas_value,
    atomic_load_u128, atomic_load_u128_relaxed, atomic_load_value, atomic_load_value_relaxed,
    atomic_store_u128, atomic_store_u128_pub, atomic_store_value, atomic_store_value_pub, fnv1a_27,
    tag,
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

        let ext_val = Value::ptr(tag::EXTERNAL_STRING, ptr);
        assert!(ext_val.is_heap_ptr());
        assert!(ext_val.is_string());
        assert_eq!(ext_val.as_ptr(), Some(ptr));
    }

    #[test]
    fn header_bit_packing_lock_and_seqlock() {
        let h = ObjectHeader::with_payload(tag::STRING, 0x05AA_55AA)
            .with_slice_mark()
            .with_panic()
            .with_lock();
        assert_eq!(h.type_id(), tag::STRING);
        assert_eq!(h.payload_27(), 0x05AA_55AA);
        assert!(h.is_slice_marked());
        assert!(h.is_panic());
        assert!(h.is_locked());
        assert!(!h.is_forwarded());

        // Non-callable value tags strip payload, lock, and flag bits.
        let vtag = h.to_value_header();
        assert_eq!(vtag.0, tag::STRING as usize);

        // Callable value tags preserve bits 32..58 (call layout id).
        let ch = ObjectHeader::with_payload(tag::CLOSURE, 777)
            .with_panic()
            .with_lock();
        let ctag = ch.to_value_header();
        assert_eq!(ctag.type_id(), tag::CLOSURE);
        assert_eq!(ctag.payload_27(), 777);
        assert_eq!(ctag.0 & PANIC_BIT, 0);
        assert_eq!(ctag.0 & LOCK_BIT, 0);

        // Seqlock version counter wraps cleanly inside 27 bits without touching type_id or lock bit.
        let max_ver = u32::try_from(SEQLOCK_VERSION_MASK).unwrap();
        let mh = ObjectHeader::with_payload(tag::MAP, max_ver).with_lock();
        assert_eq!(mh.seqlock_version(), max_ver);
        let bumped = mh.next_seqlock_version().without_lock();
        assert_eq!(bumped.type_id(), tag::MAP);
        assert_eq!(bumped.seqlock_version(), 0);
        assert!(!bumped.is_locked());

        // Forwarding header round-trip.
        let addr = 0x0000_7FFF_1234_5670usize;
        let fwd = ObjectHeader::forwarded(addr);
        assert!(fwd.is_forwarded());
        assert_eq!(fwd.forwarding_addr(), addr);

        // Clearing slice mark and lock preserves everything else.
        let unmarked = h.without_slice_mark().without_lock();
        assert!(!unmarked.is_slice_marked());
        assert!(!unmarked.is_locked());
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
        assert!(!tag::is_heap_tag(tag::RESERVED_21));

        for id in tag::FIRST_HEAP_TAG..tag::TAGS_END {
            if id == tag::RESERVED_21 {
                assert!(!tag::is_heap_tag(id));
            } else {
                assert!(tag::is_heap_tag(id));
            }
        }
        assert!(!tag::is_heap_tag(tag::TAGS_END));

        assert!(tag::is_string_tag(tag::STRING));
        assert!(tag::is_string_tag(tag::STRING_SLICE));
        assert!(tag::is_string_tag(tag::EXTERNAL_STRING));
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
        assert_eq!(size_of::<ExternalStringObject>(), 32);
        assert_eq!(align_of::<ExternalStringObject>(), 16);
        assert_eq!(align_of::<StringSliceObject>(), 16);
        assert_eq!(size_of::<ArrayObject>(), 32);
        assert_eq!(align_of::<ArrayObject>(), 16);
        assert_eq!(align_of::<ArrayStorageObject>(), 16);
        assert_eq!(align_of::<MapObject>(), 16);
        assert_eq!(align_of::<MapEntriesObject>(), 16);
        assert_eq!(align_of::<MapIndexObject>(), 16);
        assert_eq!(size_of::<BytesObject>(), 32);
        assert_eq!(align_of::<BytesObject>(), 16);
        assert_eq!(align_of::<CellObject>(), 16);
        assert_eq!(align_of::<TupleObject>(), 16);
        assert_eq!(align_of::<ClosureObject>(), 16);
        assert_eq!(align_of::<BoundMethodObject>(), 16);
        assert_eq!(align_of::<RawFunctionObject>(), 16);
        assert_eq!(align_of::<InterfaceObject>(), 16);
        assert_eq!(align_of::<TypeObject>(), 16);
        assert_eq!(size_of::<FutureObject>(), 64);
        assert_eq!(align_of::<FutureObject>(), 16);
        assert_eq!(size_of::<OSWorkerHeader>(), 160);
        assert_eq!(align_of::<OSWorkerHeader>(), 16);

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
    fn worker_header_and_export_offsets() {
        assert_eq!(size_of::<AnchorSegment>(), 40);
        assert_eq!(align_of::<AnchorSegment>(), 8);
        assert_eq!(layout::ANCHOR_SEGMENT_PREV_OFFSET, 0);
        assert_eq!(layout::ANCHOR_SEGMENT_STOP_FP_OFFSET, 8);
        assert_eq!(layout::ANCHOR_SEGMENT_SP_OFFSET, 16);
        assert_eq!(layout::ANCHOR_SEGMENT_PC_OFFSET, 24);
        assert_eq!(layout::ANCHOR_SEGMENT_FP_OFFSET, 32);

        assert_eq!(layout::OS_WORKER_ALLOCATION_CURSOR_OFFSET, 0);
        assert_eq!(layout::OS_WORKER_ALLOCATION_LIMIT_OFFSET, 8);
        assert_eq!(layout::OS_WORKER_STACK_LIMIT_OFFSET, 16);
        assert_eq!(layout::OS_WORKER_ANCHOR_HEAD_OFFSET, 24);
        assert_eq!(layout::OS_WORKER_GLOBALS_PTR_OFFSET, 32);
        assert_eq!(layout::OS_WORKER_GLOBALS_LEN_OFFSET, 40);
        assert_eq!(layout::OS_WORKER_THROWN_VALUE_OFFSET, 48);
        assert_eq!(layout::OS_WORKER_THROWN_CONTEXT_OFFSET, 64);
        assert_eq!(layout::OS_WORKER_HAS_EXCEPTION_OFFSET, 80);
        assert_eq!(layout::OS_WORKER_ID_OFFSET, 88);
        assert_eq!(layout::OS_WORKER_RUST_DEPTH_OFFSET, 92);
        assert_eq!(layout::OS_WORKER_CURRENT_TASK_OFFSET, 96);
        assert_eq!(layout::OS_WORKER_SCHEDULER_SP_OFFSET, 104);
        assert_eq!(layout::OS_WORKER_RUNTIME_OFFSET, 112);
        assert_eq!(layout::OS_WORKER_ALLOCATION_BUFFER_SIZE_OFFSET, 120);
        assert_eq!(layout::OS_WORKER_SAFEPOINT_STATE_OFFSET, 128);
        assert_eq!(layout::OS_WORKER_PARK_FLAGS_OFFSET, 132);
        assert_eq!(layout::OS_WORKER_TELEMETRY_STATE_OFFSET, 136);
        assert_eq!(layout::OS_WORKER_SCHEDULER_TEB_SAVE_OFFSET, 144);
        assert_eq!(layout::OS_WORKER_HEADER_SIZE, 160);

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

        let val_bytes: [u8; 16] = unsafe { core::mem::transmute(val) };
        let u128_bytes: [u8; 16] = raw.to_le_bytes();
        assert_eq!(val_bytes, u128_bytes);
        assert_eq!(&val_bytes[0..8], &header.to_le_bytes());
        assert_eq!(&val_bytes[8..16], &payload.to_le_bytes());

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
    fn atomic_value_and_u128_load_store_and_cas() {
        let mut slot = Value::NULL;
        let ptr = &raw mut slot;

        let loaded0 = unsafe { atomic_load_value(ptr) };
        assert_eq!(loaded0, Value::NULL);

        let v1 = Value::int(0x1122_3344_5566_7788);
        unsafe { atomic_store_value(ptr, v1) };
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        let v2 = Value::from_parts(0x0000_0005_0000_0011, 0x0000_7FFF_DEAD_BEE0);
        let wrong_hdr = Value::from_parts(tag::FLOAT as usize, v1.payload.0);
        assert_eq!(unsafe { atomic_cas_value(ptr, wrong_hdr, v2) }, Err(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        let wrong_pay = Value::int(0x1122_3344_5566_7789);
        assert_eq!(unsafe { atomic_cas_value(ptr, wrong_pay, v2) }, Err(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v1);

        assert_eq!(unsafe { atomic_cas_value(ptr, v1, v2) }, Ok(v1));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v2);

        assert_eq!(unsafe { atomic_cas_value(ptr, v1, Value::NULL) }, Err(v2));
        assert_eq!(unsafe { atomic_load_value(ptr) }, v2);

        assert_eq!(unsafe { atomic_cas_value(ptr, v2, Value::NULL) }, Ok(v2));
        assert_eq!(unsafe { atomic_load_value(ptr) }, Value::NULL);

        // Relaxed load & publication-safe store roundtrip for Value and raw u128.
        unsafe { atomic_store_value_pub(ptr, v1) };
        assert_eq!(unsafe { atomic_load_value_relaxed(ptr) }, v1);
        unsafe { atomic_store_value_pub(ptr, v2) };
        assert_eq!(unsafe { atomic_load_value_relaxed(ptr) }, v2);

        let mut pair: u128 = 0;
        let pair_ptr = &raw mut pair;
        unsafe { atomic_store_u128_pub(pair_ptr, 42, 0x1234_5678_9ABC_DEF0) };
        assert_eq!(
            unsafe { atomic_load_u128_relaxed(pair_ptr) },
            (42usize, 0x1234_5678_9ABC_DEF0usize)
        );
    }
}

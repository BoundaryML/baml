use std::ptr::NonNull;

use bex2_abi::{
    OSWorker, RtPanic, instance_slots_ptr, value_as_raw_ptr, value_from_parts, value_layout,
    write_out,
};
use bex2_heap_types::{
    ArrayObject, BytesObject, CellObject, InstanceObject, ObjectLayout, SLOT_REF_ARRAY_ELEM,
    SLOT_REF_CELL, SLOT_REF_FIELD, SLOT_REF_MAP_ENTRY, SLOT_REF_MUTEX_SLOT, SharedValue,
    SlotRefObject, ThinPtr, Value,
};

use crate::ops::{
    array_get, array_set, map_get, map_replace_existing, mark_borrowed_value, resolve_array_index,
    snapshot_array_len_and_storage,
};

unsafe fn resolve_instance_field_slot(
    w: &mut OSWorker,
    obj_val: Value,
    field_idx: i64,
    not_instance_msg: &'static str,
) -> Option<(usize, *mut SharedValue)> {
    if unsafe { value_layout(obj_val) } != Some(ObjectLayout::Instance) {
        w.throw_panic(RtPanic::UserPanic(not_instance_msg));
        return None;
    }
    let raw = value_as_raw_ptr(obj_val);
    let inst = unsafe {
        ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())).as_ref()
    };
    let ta_count = usize::from(*inst.type_args());
    let field_count = usize::from(*inst.fields());
    let Ok(idx) = usize::try_from(field_idx) else {
        w.throw_panic(RtPanic::InvalidFieldAccess {
            field_index: field_idx,
            field_count: i64::try_from(field_count).unwrap_or(i64::MAX),
        });
        return None;
    };
    if idx >= field_count {
        w.throw_panic(RtPanic::InvalidFieldAccess {
            field_index: field_idx,
            field_count: i64::try_from(field_count).unwrap_or(i64::MAX),
        });
        return None;
    }
    let slot = unsafe { instance_slots_ptr(raw).add(ta_count + idx) };
    Some((idx, slot))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_new_cell(
    worker: *mut OSWorker,
    cell_hdr: u64,
    cell_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let cell_val = value_from_parts(cell_hdr, cell_pay);
    let sr = w.alloc_slot_ref_val(SLOT_REF_CELL, cell_val, 0, Value::NULL);
    unsafe { write_out(out, sr) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_new_field(
    worker: *mut OSWorker,
    obj_hdr: u64,
    obj_pay: u64,
    field_idx: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let obj_val = value_from_parts(obj_hdr, obj_pay);
    let Some((idx, slot)) = (unsafe {
        resolve_instance_field_slot(
            w,
            obj_val,
            field_idx,
            "slot_ref_new_field: expected instance",
        )
    }) else {
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let existing = unsafe { (*slot).get_relaxed() };
    if unsafe { value_layout(existing) } == Some(ObjectLayout::SlotRef) {
        unsafe { write_out(out, existing) };
        return;
    }
    let sr = w.alloc_slot_ref_val(SLOT_REF_FIELD, obj_val, idx as u64, Value::NULL);
    unsafe { write_out(out, sr) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_new_array_elem(
    worker: *mut OSWorker,
    arr_hdr: u64,
    arr_pay: u64,
    idx: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arr_val = value_from_parts(arr_hdr, arr_pay);
    let layout = unsafe { value_layout(arr_val) };
    let len = match layout {
        Some(ObjectLayout::Array) => {
            let arr = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
            let (len, _) = unsafe { snapshot_array_len_and_storage(arr) };
            len
        }
        Some(ObjectLayout::Bytes) => {
            let bytes = unsafe { &*value_as_raw_ptr(arr_val).cast::<BytesObject>() };
            bytes.as_atomic_slice().len()
        }
        _ => {
            w.throw_panic(RtPanic::UserPanic(
                "slot_ref_new_array_elem: expected array",
            ));
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };
    let Some(resolved) = resolve_array_index(len, idx) else {
        w.throw_panic(RtPanic::IndexOutOfBounds {
            index: idx,
            length: i64::try_from(len).unwrap_or(i64::MAX),
        });
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let sr = w.alloc_slot_ref_val(SLOT_REF_ARRAY_ELEM, arr_val, resolved as u64, Value::NULL);
    unsafe { write_out(out, sr) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_new_map_entry(
    worker: *mut OSWorker,
    map_hdr: u64,
    map_pay: u64,
    key_hdr: u64,
    key_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let map_val = value_from_parts(map_hdr, map_pay);
    let key_val = value_from_parts(key_hdr, key_pay);
    let mark = w.root_mark();
    let r_map = w.push_root(map_val);
    let r_key = w.push_root(key_val);
    let _ = unsafe { map_get(w, w.get_root(r_map), w.get_root(r_key)) };
    if w.has_exception() {
        w.pop_roots_to(mark);
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let cur_map = w.get_root(r_map);
    let borrowed_key = unsafe { mark_borrowed_value(w.get_root(r_key)) };
    let sr = w.alloc_slot_ref_val(SLOT_REF_MAP_ENTRY, cur_map, 0, borrowed_key);
    w.pop_roots_to(mark);
    unsafe { write_out(out, sr) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_new_mutex(
    worker: *mut OSWorker,
    mutex_hdr: u64,
    mutex_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let mutex_val = value_from_parts(mutex_hdr, mutex_pay);
    let sr = w.alloc_slot_ref_val(SLOT_REF_MUTEX_SLOT, mutex_val, 0, Value::NULL);
    unsafe { write_out(out, sr) };
}

/// Reads the current value from a GC-traced [`SlotRefObject`].
pub unsafe fn slot_ref_load(w: &mut OSWorker, ref_val: Value) -> Value {
    if unsafe { value_layout(ref_val) } != Some(ObjectLayout::SlotRef) {
        w.throw_panic(RtPanic::UserPanic("slot_ref_load: expected SlotRef"));
        return Value::NULL;
    }
    let sr = unsafe { &*value_as_raw_ptr(ref_val).cast::<SlotRefObject>() };
    let kind = sr.kind;
    let base = sr.base.get_relaxed();
    let index = sr.index;
    let key = sr.key.get_relaxed();

    match kind {
        SLOT_REF_CELL => {
            if unsafe { value_layout(base) } != Some(ObjectLayout::Cell) {
                w.throw_panic(RtPanic::UserPanic("slot_ref_load: expected Cell"));
                return Value::NULL;
            }
            let cell = unsafe { &*value_as_raw_ptr(base).cast::<CellObject>() };
            cell.value.get_relaxed()
        }
        SLOT_REF_FIELD => {
            let field_idx = i64::try_from(index).unwrap_or(i64::MAX);
            let Some((_, slot)) = (unsafe {
                resolve_instance_field_slot(w, base, field_idx, "slot_ref_load: expected Instance")
            }) else {
                return Value::NULL;
            };
            unsafe { (*slot).get_relaxed() }
        }
        SLOT_REF_ARRAY_ELEM => {
            let idx = i64::try_from(index).unwrap_or(i64::MAX);
            unsafe { array_get(w, base, idx) }
        }
        SLOT_REF_MAP_ENTRY => unsafe { map_get(w, base, key) },
        SLOT_REF_MUTEX_SLOT => unsafe { bex2_scheduler::mutex_load(w, base) },
        _ => {
            w.throw_panic(RtPanic::UserPanic("slot_ref_load: invalid SlotRef kind"));
            Value::NULL
        }
    }
}

/// Writes `new_val` through a GC-traced [`SlotRefObject`] with proper generational GC write barriers.
pub unsafe fn slot_ref_store(w: &mut OSWorker, ref_val: Value, new_val: Value) -> Value {
    if unsafe { value_layout(ref_val) } != Some(ObjectLayout::SlotRef) {
        w.throw_panic(RtPanic::UserPanic("slot_ref_store: expected SlotRef"));
        return Value::NULL;
    }
    let sr = unsafe { &*value_as_raw_ptr(ref_val).cast::<SlotRefObject>() };
    let kind = sr.kind;
    let base = sr.base.get_relaxed();
    let index = sr.index;
    let key = sr.key.get_relaxed();

    match kind {
        SLOT_REF_CELL => {
            if unsafe { value_layout(base) } != Some(ObjectLayout::Cell) {
                w.throw_panic(RtPanic::UserPanic("slot_ref_store: expected Cell"));
                return Value::NULL;
            }
            let cell = value_as_raw_ptr(base).cast::<CellObject>();
            w.heap().store_slot(
                w.no_gc(),
                unsafe { &(*cell).value },
                new_val.without_borrowed(),
            );
        }
        SLOT_REF_FIELD => {
            let field_idx = i64::try_from(index).unwrap_or(i64::MAX);
            let Some((_, slot)) = (unsafe {
                resolve_instance_field_slot(w, base, field_idx, "slot_ref_store: expected Instance")
            }) else {
                return Value::NULL;
            };
            w.heap()
                .store_slot(w.no_gc(), unsafe { &*slot }, new_val.without_borrowed());
        }
        SLOT_REF_ARRAY_ELEM => {
            let idx = i64::try_from(index).unwrap_or(i64::MAX);
            unsafe { array_set(w, base, idx, new_val.without_borrowed()) };
        }
        SLOT_REF_MAP_ENTRY => {
            let _ = unsafe { map_replace_existing(w, base, key, new_val.without_borrowed()) };
        }
        SLOT_REF_MUTEX_SLOT => unsafe {
            bex2_scheduler::mutex_store(w, base, new_val.without_borrowed());
        },
        _ => {
            w.throw_panic(RtPanic::UserPanic("slot_ref_store: invalid SlotRef kind"));
        }
    }
    Value::NULL
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_load(
    worker: *mut OSWorker,
    ref_hdr: u64,
    ref_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = unsafe { slot_ref_load(w, value_from_parts(ref_hdr, ref_pay)) };
    unsafe { write_out(out, val) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_slot_ref_store(
    worker: *mut OSWorker,
    ref_hdr: u64,
    ref_pay: u64,
    new_hdr: u64,
    new_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let res = unsafe {
        slot_ref_store(
            w,
            value_from_parts(ref_hdr, ref_pay),
            value_from_parts(new_hdr, new_pay),
        )
    };
    unsafe { write_out(out, res) };
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use baml_type::TyTemplate;
    use bex2_abi::{OSWorker, value_to_parts};
    use bex2_heap::{
        ArenaAlloc, PackageArenaBuilder, PackageArenaSizer, StackMaps, class_alloc_size,
        read_string_str,
    };
    use bex2_heap_types::{
        ArenaList, ArenaMap, ArenaOption, ClassField, ClassFieldAttributes, ClassKind, ClassObject,
        Object, ObjectLayout, RustPayloadKind, SharedStr, ThinPtr, TombstoneObject, TypeTag, Value,
        write_header,
    };

    use super::*;
    use crate::ops::{array_push, map_set};

    fn make_test_worker() -> Box<OSWorker> {
        OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 64 * 1024)
    }

    fn make_test_class(w: &OSWorker, fields: &[&str], type_args: u16) -> ThinPtr<ClassObject> {
        let cls_size = class_alloc_size(fields.len());
        let mut sizer = PackageArenaSizer::new();
        sizer.alloc_unsized_object::<ClassObject>(cls_size);
        let mut builder = PackageArenaBuilder::new(sizer.capacity());
        let raw = builder.reserve_unsized_slot(cls_size).as_ptr();
        #[allow(clippy::ptr_as_ptr)]
        let prefix =
            ptr::slice_from_raw_parts_mut(raw.cast::<TombstoneObject>(), 0) as *mut ClassObject;
        let cls_ptr = unsafe {
            write_header(raw, ObjectLayout::Class);
            (&raw mut (*prefix).field_count).write(u16::try_from(fields.len()).unwrap());
            (&raw mut (*prefix).type_args).write(type_args);
            (&raw mut (*prefix).kind).write(ClassKind::empty());
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(500));
            (&raw mut (*prefix).name).write(SharedStr::from("SlotRefTestClass"));
            (&raw mut (*prefix).package).write(None);
            (&raw mut (*prefix).namespace_path).write(None);
            (&raw mut (*prefix).docstring).write(None);
            (&raw mut (*prefix).methods).write(ArenaMap::empty());
            (&raw mut (*prefix).drop_hook).write(ArenaOption::None);
            (&raw mut (*prefix).tags).write(ArenaList::empty());
            (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
            let fields_ptr = (&raw mut (*prefix).fields).cast::<ClassField>();
            for (fi, &fname) in fields.iter().enumerate() {
                fields_ptr.add(fi).write(ClassField {
                    name: SharedStr::from(fname),
                    ty: TyTemplate::Unknown,
                    docstring: None,
                    attrs: ClassFieldAttributes {
                        alias: None,
                        skip: false,
                        json_rename: None,
                        json_flatten: false,
                        json_fallback: false,
                        json_omit_null: false,
                    },
                    tags: ArenaList::empty(),
                });
            }
            let ptr = ThinPtr::<ClassObject>::from_addr(NonNull::new_unchecked(raw.cast()));
            builder.register_object_drop(ptr.cast::<Object>());
            ptr
        };
        let arena = builder.finish();
        unsafe { w.heap().register_owned_arena(arena, None) };
        cls_ptr
    }

    #[test]
    fn slot_ref_load_store_all_five_kinds() {
        let mut w = make_test_worker();
        let w_ptr = &raw mut *w;

        // 1. Cell
        let cell = w.alloc_cell_val(Value::int(11));
        let (ch, cp) = value_to_parts(cell);
        let mut sr_cell = Value::NULL;
        unsafe { baml_rt_slot_ref_new_cell(w_ptr, ch, cp, &raw mut sr_cell) };
        let r_sr_cell = w.push_root(sr_cell);
        let mut loaded = Value::NULL;
        let (sh, sp) = value_to_parts(w.get_root(r_sr_cell));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(11));

        // Promote cell + SlotRef to Old-Gen, then store a fresh nursery string!
        w.collect_minor(0);
        w.collect_minor(0);
        let new_str = w.alloc_string_val("updated_cell");
        let (sh, sp) = value_to_parts(w.get_root(r_sr_cell));
        let (vh, vp) = value_to_parts(new_str);
        let mut store_out = Value::NULL;
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut store_out) };
        w.collect_minor(0);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_cell));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(unsafe { read_string_str(loaded) }, Some("updated_cell"));

        // 2. Field (with 1 leading type_arg slot to verify offset math!)
        let cls = make_test_class(&w, &["a", "b"], 1);
        let unknown_ty = unsafe {
            Value::object(
                bex2_abi::TAG_OBJ_TYPE,
                w.sentinels().unknown_type.cast::<Object>(),
            )
        };
        let inst =
            unsafe { w.alloc_instance(cls, &[unknown_ty], &[Value::int(100), Value::int(200)]) };
        let inst_val = unsafe { bex2_heap::instance_to_value(inst) };
        let (ih, ip) = value_to_parts(inst_val);
        let mut sr_field = Value::NULL;
        unsafe { baml_rt_slot_ref_new_field(w_ptr, ih, ip, 1, &raw mut sr_field) };
        assert!(!w.has_exception());
        let r_sr_field = w.push_root(sr_field);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_field));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(200));
        let (vh, vp) = value_to_parts(Value::int(222));
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut store_out) };
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(222));

        // OOB field index must throw
        let mut bad_sr = Value::NULL;
        unsafe { baml_rt_slot_ref_new_field(w_ptr, ih, ip, 5, &raw mut bad_sr) };
        assert!(w.has_exception());
        w.clear_exception();

        // 3. ArrayElem (including negative index + OOB check)
        let int_ty = w.sentinels().int_type;
        let arr = w.alloc_array_val(3, int_ty);
        let r_arr = w.push_root(arr);
        unsafe {
            let a = w.get_root(r_arr);
            array_push(&mut w, a, Value::int(10));
            let a = w.get_root(r_arr);
            array_push(&mut w, a, Value::int(20));
            let a = w.get_root(r_arr);
            array_push(&mut w, a, Value::int(30));
        }
        let (ah, ap) = value_to_parts(w.get_root(r_arr));
        let mut sr_arr = Value::NULL;
        unsafe { baml_rt_slot_ref_new_array_elem(w_ptr, ah, ap, -1, &raw mut sr_arr) };
        assert!(!w.has_exception());
        let r_sr_arr = w.push_root(sr_arr);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_arr));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(30));
        let (vh, vp) = value_to_parts(Value::int(33));
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut store_out) };
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(33));

        // OOB array elem must throw IndexOutOfBounds
        let (ah, ap) = value_to_parts(w.get_root(r_arr));
        unsafe { baml_rt_slot_ref_new_array_elem(w_ptr, ah, ap, 99, &raw mut bad_sr) };
        assert!(w.has_exception());
        w.clear_exception();

        // 4. MapEntry
        let str_ty = w.sentinels().string_type;
        let map = w.alloc_map_val(4, str_ty, int_ty);
        let r_map = w.push_root(map);
        let key = w.alloc_string_val("alpha");
        let r_key = w.push_root(key);
        let (mv, kv) = (w.get_root(r_map), w.get_root(r_key));
        unsafe { map_set(&mut w, mv, kv, Value::int(7)) };
        let (mh, mp) = value_to_parts(w.get_root(r_map));
        let (kh, kp) = value_to_parts(w.get_root(r_key));
        let mut sr_map = Value::NULL;
        unsafe { baml_rt_slot_ref_new_map_entry(w_ptr, mh, mp, kh, kp, &raw mut sr_map) };
        let r_sr_map = w.push_root(sr_map);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_map));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(7));
        let (vh, vp) = value_to_parts(Value::int(77));
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut store_out) };
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(77));

        // 5. MutexSlot
        let (init_h, init_p) = value_to_parts(Value::int(5));
        let mut mutex_val = Value::NULL;
        unsafe {
            bex2_scheduler::baml_rt_mutex_new(
                w_ptr,
                ptr::null(),
                ptr::null(),
                init_h,
                init_p,
                &raw mut mutex_val,
            );
        }
        let r_mutex = w.push_root(mutex_val);
        let (mxh, mxp) = value_to_parts(w.get_root(r_mutex));
        let mut sr_mutex = Value::NULL;
        unsafe { baml_rt_slot_ref_new_mutex(w_ptr, mxh, mxp, &raw mut sr_mutex) };
        let r_sr_mutex = w.push_root(sr_mutex);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_mutex));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(loaded.as_int(), Some(5));

        // Promote Mutex to Old-Gen, then store a nursery string through SlotRef and run Minor GC!
        w.collect_minor(0);
        w.collect_minor(0);
        let nursery_str = w.alloc_string_val("mutex_via_slot_ref");
        let (sh, sp) = value_to_parts(w.get_root(r_sr_mutex));
        let (vh, vp) = value_to_parts(nursery_str);
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut store_out) };
        w.collect_minor(0);
        let (sh, sp) = value_to_parts(w.get_root(r_sr_mutex));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert_eq!(
            unsafe { read_string_str(loaded) },
            Some("mutex_via_slot_ref")
        );
    }

    #[test]
    fn slot_ref_map_entry_validates_borrows_key_and_replaces_in_place() {
        let mut w = make_test_worker();
        let w_ptr = &raw mut *w;
        let unk = w.sentinels().unknown_type;
        let map = w.alloc_map_val(4, unk, unk);
        let r_map = w.push_root(map);
        let key = w.alloc_tuple_val(&[(unk, Value::int(42))]);
        let r_key = w.push_root(key);

        // Missing key must throw MapKeyNotFound.
        let (mh, mp) = value_to_parts(w.get_root(r_map));
        let (kh, kp) = value_to_parts(w.get_root(r_key));
        let mut bad_sr = Value::NULL;
        unsafe { baml_rt_slot_ref_new_map_entry(w_ptr, mh, mp, kh, kp, &raw mut bad_sr) };
        assert!(w.has_exception());
        w.clear_exception();

        // Insert key, create SlotRef, verify sr.key is marked BORROWED.
        let old_arr = w.alloc_array_val(0, unk);
        let r_old = w.push_root(old_arr);
        let (mv, kv, ov) = (w.get_root(r_map), w.get_root(r_key), w.get_root(r_old));
        unsafe { map_set(&mut w, mv, kv, ov) };
        let (mh, mp) = value_to_parts(w.get_root(r_map));
        let (kh, kp) = value_to_parts(w.get_root(r_key));
        let mut sr_map = Value::NULL;
        unsafe { baml_rt_slot_ref_new_map_entry(w_ptr, mh, mp, kh, kp, &raw mut sr_map) };
        assert!(!w.has_exception());
        let sr_obj = unsafe { &*value_as_raw_ptr(sr_map).cast::<SlotRefObject>() };
        assert!(sr_obj.key.get_relaxed().is_borrowed());
        let r_sr = w.push_root(sr_map);

        // Store through SlotRef with BORROWED new_val: must strip BORROWED, update in-place,
        // and NEVER queue key or old_val onto pending_drops.
        let new_arr = w.alloc_array_val(0, unk);
        let r_new = w.push_root(new_arr);
        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        let (vh, vp) = value_to_parts(w.get_root(r_new).with_borrowed());
        let mut out = Value::NULL;
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut out) };
        assert!(!w.has_exception());
        assert!(w.ext.pending_drops.is_empty());

        let mut loaded = Value::NULL;
        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut loaded) };
        assert!(!loaded.is_borrowed());
        assert_eq!(loaded.to_words(), w.get_root(r_new).to_words());

        // Concurrently remove key; next store must throw MapKeyNotFound and queue unconsumed new_val.
        let (mv, kv) = (w.get_root(r_map), w.get_root(r_key));
        let _ = unsafe { crate::ops::map_remove(&mut w, mv, kv) };
        w.ext.pending_drops.clear();
        let unconsumed = w.alloc_array_val(0, unk);
        let r_unc = w.push_root(unconsumed);
        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        let (vh, vp) = value_to_parts(w.get_root(r_unc));
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut out) };
        assert!(w.has_exception());
        w.clear_exception();
        assert_eq!(w.ext.pending_drops.len(), 1);
        assert_eq!(
            w.ext.pending_drops.pop().unwrap().to_words(),
            w.get_root(r_unc).to_words()
        );
    }

    #[test]
    fn drop_step_slot_ref_cell_and_bound_method() {
        let mut w = make_test_worker();
        let w_ptr = &raw mut *w;
        let unk = w.sentinels().unknown_type;

        // SlotRef(Cell): mutate cell from arr1 -> arr2, then drop_step must push arr2 only.
        let arr1 = w.alloc_array_val(0, unk);
        let r_a1 = w.push_root(arr1);
        let arr2 = w.alloc_array_val(0, unk);
        let r_a2 = w.push_root(arr2);
        let cell = w.alloc_cell_val(w.get_root(r_a1));
        let r_cell = w.push_root(cell);
        let sr = w.alloc_slot_ref_val(SLOT_REF_CELL, w.get_root(r_cell), 0, Value::NULL);
        let r_sr = w.push_root(sr);

        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        let (vh, vp) = value_to_parts(w.get_root(r_a2));
        let mut out = Value::NULL;
        unsafe { baml_rt_slot_ref_store(w_ptr, sh, sp, vh, vp, &raw mut out) };

        let stack = w.alloc_array_val(4, unk);
        let r_stack = w.push_root(stack);
        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        let (sth, stp) = value_to_parts(w.get_root(r_stack));
        let mut thunk = Value::NULL;
        unsafe { crate::ops::baml_rt_drop_step(w_ptr, sh, sp, sth, stp, &raw mut thunk) };
        assert!(thunk.is_null());
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack)) }, 1);
        let cur_stack = w.get_root(r_stack);
        let pushed = unsafe { crate::ops::array_get(&mut w, cur_stack, 0) };
        assert_eq!(pushed.to_words(), w.get_root(r_a2).to_words());
        // Cell was cleared to NULL.
        let mut after = Value::NULL;
        let (sh, sp) = value_to_parts(w.get_root(r_sr));
        unsafe { baml_rt_slot_ref_load(w_ptr, sh, sp, &raw mut after) };
        assert!(after.is_null());

        // BoundMethod: owned droppable receiver is pushed; borrowed receiver is skipped.
        let raw_fn = w.runtime().synthetic_closure_fn(0, 0);
        let entry = unsafe { raw_fn.as_ref().entry };
        let a1_live = w.get_root(r_a1);
        let bm_owned = unsafe {
            crate::reflect::callable::alloc_bound_method_val(&mut w, entry, raw_fn, a1_live, &[], 0)
        };
        let r_bm_owned = w.push_root(bm_owned);
        let a1_borrowed = w.get_root(r_a1).with_borrowed();
        let bm_borrowed = unsafe {
            crate::reflect::callable::alloc_bound_method_val(
                &mut w,
                entry,
                raw_fn,
                a1_borrowed,
                &[],
                0,
            )
        };
        let r_bm_borrowed = w.push_root(bm_borrowed);

        assert!(unsafe { crate::ops::is_potentially_droppable_value(w.get_root(r_bm_owned)) });
        assert!(!unsafe { crate::ops::is_potentially_droppable_value(w.get_root(r_bm_borrowed)) });

        let stack2 = w.alloc_array_val(4, unk);
        let r_stack2 = w.push_root(stack2);
        let (bh, bp) = value_to_parts(w.get_root(r_bm_owned));
        let (sth, stp) = value_to_parts(w.get_root(r_stack2));
        unsafe { crate::ops::baml_rt_drop_step(w_ptr, bh, bp, sth, stp, &raw mut thunk) };
        assert_eq!(unsafe { crate::ops::array_len(w.get_root(r_stack2)) }, 1);
        let cur_stack2 = w.get_root(r_stack2);
        let pushed_recv = unsafe { crate::ops::array_get(&mut w, cur_stack2, 0) };
        assert_eq!(pushed_recv.to_words(), w.get_root(r_a1).to_words());
    }
}

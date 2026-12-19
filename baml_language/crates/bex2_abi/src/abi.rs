use core::{
    ffi::c_void,
    mem::{offset_of, size_of},
    ptr, slice,
};

pub use bex2_heap::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, AnchorSegment,
    ROOT_IS_VALUE, STACK_MAP_VALUE, instance_alloc_size, instance_to_value, rust_instance_to_value,
    truncate_class_tag, truncate_enum_tag,
};
use bex2_heap_types::{
    AbiFn, AbiPtr, AbiUsize, ClassObject, EnumVariantObject, InstanceObject, MapEntry, Object,
    ObjectLayout, Ref, RustInstanceObject, SmallStringObject, StringObject, StringSliceObject,
    ThinPtr, TruncatedTypeTag, TypeObject, Value, ValueHeaderFlags, usize_from_u64,
};

pub const EXPORT_TABLE_SYMBOL: &str = "baml_export_table";

pub const PACK_DISPATCH_SYMBOL: &str = "baml_pack_dispatch";

pub const STACK_MAPS_SYMBOL: &str = "baml_stack_maps";

pub const UNWIND_TABLE_SYMBOL: &str = "baml_unwind_table";

pub const PROGRAM_INIT_SYMBOL: &str = "baml_program_init";

pub const GLOBAL_COUNT_SYMBOL: &str = "baml_global_count";

pub const STATIC_META_SYMBOL: &str = "__baml_static_meta";

pub const STATIC_FN_PTRS_SYMBOL: &str = "__baml_static_fn_ptrs";

pub const STATIC_TABLES_SYMBOL: &str = "__baml_static_tables";

pub const EXPORT_TABLE_VERSION: u32 = 1;

pub const PACK_MODE_LIBRARY: u32 = 0;

pub const PACK_MODE_SINGLE: u32 = 1;

pub const PACK_MODE_SUBCOMMANDS: u32 = 2;

pub const FUTURE_PENDING: u64 = 0;

pub type TrampolineFn = unsafe extern "C" fn(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    type_args: *const Value,
    type_arg_count: usize,
);

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValueParts {
    pub hdr: u64,
    pub pay: u64,
}

impl ValueParts {
    #[inline]
    pub const fn from_value(value: Value) -> Self {
        let (hdr, pay) = value_to_parts(value);
        Self { hdr, pay }
    }

    #[inline]
    pub const unsafe fn to_value(self) -> Value {
        value_from_parts(self.hdr, self.pay)
    }
}

pub type ProgramInitFn = unsafe extern "C" fn(worker: *mut c_void);

pub type CleanupFn = unsafe extern "C" fn(worker: *mut c_void, instance_ptr: *mut u8);

pub const HOOK_STEP_DONE: u8 = 0;
pub const HOOK_STEP_CALL: u8 = 1;
pub const HOOK_STEP_TAIL_CALL: u8 = 2;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct HookStepOut {
    pub state_or_result: Value,
    pub roots: Value,
    pub fn_ptr: AbiPtr<c_void>,
    pub argc: u64,
    pub args: [Value; 2],
    pub type_arg_count: u64,
    pub pad: u64,
    pub type_args_arr: Value,
}

impl HookStepOut {
    pub const ZERO: Self = Self {
        state_or_result: Value::NULL,
        roots: Value::NULL,
        fn_ptr: AbiPtr::null(),
        argc: 0,
        args: [Value::NULL; 2],
        type_arg_count: 0,
        pad: 0,
        type_args_arr: Value::NULL,
    };

    #[inline]
    pub fn write_done(&mut self, result: Value) -> u8 {
        self.state_or_result = result;
        self.roots = Value::NULL;
        self.fn_ptr = AbiPtr::null();
        self.argc = 0;
        self.args = [Value::NULL; 2];
        self.type_arg_count = 0;
        self.pad = 0;
        self.type_args_arr = Value::NULL;
        HOOK_STEP_DONE
    }

    #[inline]
    pub fn write_tail_call(
        &mut self,
        fn_ptr: *const c_void,
        args: [Value; 2],
        argc: usize,
        type_args_arr: Value,
        type_arg_count: usize,
    ) -> u8 {
        self.state_or_result = Value::NULL;
        self.roots = Value::NULL;
        self.fn_ptr = AbiPtr::new(fn_ptr);
        self.argc = argc as u64;
        self.args = args;
        self.type_arg_count = type_arg_count as u64;
        self.pad = 0;
        self.type_args_arr = type_args_arr;
        HOOK_STEP_TAIL_CALL
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn write_call(
        &mut self,
        state: Value,
        roots: Value,
        fn_ptr: *const c_void,
        args: [Value; 2],
        argc: usize,
        type_args_arr: Value,
        type_arg_count: usize,
    ) -> u8 {
        self.state_or_result = state;
        self.roots = roots;
        self.fn_ptr = AbiPtr::new(fn_ptr);
        self.argc = argc as u64;
        self.args = args;
        self.type_arg_count = type_arg_count as u64;
        self.pad = 0;
        self.type_args_arr = type_args_arr;
        HOOK_STEP_CALL
    }
}

pub const HOOK_STEP_OUT_SIZE: usize = size_of::<HookStepOut>();
pub const HOOK_STEP_STATE_OR_RESULT_OFFSET: usize = offset_of!(HookStepOut, state_or_result);
pub const HOOK_STEP_ROOTS_OFFSET: usize = offset_of!(HookStepOut, roots);
pub const HOOK_STEP_FN_PTR_OFFSET: usize = offset_of!(HookStepOut, fn_ptr);
pub const HOOK_STEP_ARGC_OFFSET: usize = offset_of!(HookStepOut, argc);
pub const HOOK_STEP_ARGS_OFFSET: usize = offset_of!(HookStepOut, args);
pub const HOOK_STEP_TYPE_ARG_COUNT_OFFSET: usize = offset_of!(HookStepOut, type_arg_count);
pub const HOOK_STEP_TYPE_ARGS_ARR_OFFSET: usize = offset_of!(HookStepOut, type_args_arr);

const _: () = {
    assert!(HOOK_STEP_OUT_SIZE == 112);
    assert!(core::mem::align_of::<HookStepOut>() == 16);
    assert!(HOOK_STEP_STATE_OR_RESULT_OFFSET == 0);
    assert!(HOOK_STEP_ROOTS_OFFSET == 16);
    assert!(HOOK_STEP_FN_PTR_OFFSET == 32);
    assert!(HOOK_STEP_ARGC_OFFSET == 40);
    assert!(HOOK_STEP_ARGS_OFFSET == 48);
    assert!(HOOK_STEP_TYPE_ARG_COUNT_OFFSET == 80);
    assert!(HOOK_STEP_TYPE_ARGS_ARR_OFFSET == 96);
};

#[repr(C)]
pub struct PreparedCallArgs {
    pub args: AbiPtr<Value>,
    pub arg_count: u64,
    pub type_args: AbiPtr<Value>,
    pub type_arg_count: u64,
}

impl PreparedCallArgs {
    pub unsafe fn args<'a>(&self) -> &'a [Value] {
        unsafe { slice::from_raw_parts(self.args.get(), usize_from_u64(self.arg_count)) }
    }

    pub unsafe fn type_args<'a>(&self) -> &'a [Value] {
        unsafe { slice::from_raw_parts(self.type_args.get(), usize_from_u64(self.type_arg_count)) }
    }
}

const _: () = {
    assert!(size_of::<PreparedCallArgs>() == 32);
    assert!(offset_of!(PreparedCallArgs, arg_count) == 8);
    assert!(offset_of!(PreparedCallArgs, type_args) == 16);
    assert!(offset_of!(PreparedCallArgs, type_arg_count) == 24);
};

pub const PREPARED_CALL_ARGS_SIZE: usize = size_of::<PreparedCallArgs>();
pub const PREPARED_CALL_ARGS_ARGS_OFFSET: usize = offset_of!(PreparedCallArgs, args);
pub const PREPARED_CALL_ARGS_ARG_COUNT_OFFSET: usize = offset_of!(PreparedCallArgs, arg_count);
pub const PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET: usize = offset_of!(PreparedCallArgs, type_args);
pub const PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET: usize =
    offset_of!(PreparedCallArgs, type_arg_count);

pub const CLASS_HOOK_FROM_JSON: &str = "$hook.from_json";
pub const CLASS_HOOK_TO_JSON: &str = "$hook.to_json";
pub const CLASS_HOOK_EQ: &str = "$hook.eq";
pub const CLASS_HOOK_HASH: &str = "$hook.hash";
pub const CLASS_HOOK_TO_STRING: &str = "$hook.to_string";
pub const CLASS_HOOK_CLEANUP: &str = "$hook.cleanup";

#[inline]
pub unsafe fn lookup_class_hook_ptr(cls: Ref<'_, ClassObject>, name: &str) -> Option<*const u8> {
    let methods = unsafe { cls.methods().as_slice_unchecked() };
    for MapEntry {
        key: mname,
        value: fn_ptr,
    } in methods
    {
        if &**mname == name {
            return Some(unsafe { fn_ptr.as_ref().entry.as_ptr().as_ptr().cast_const() });
        }
    }
    None
}

#[inline]
pub unsafe fn lookup_class_cleanup(
    cls: Ref<'_, ClassObject>,
    method_idx: u32,
) -> Option<CleanupFn> {
    let methods = unsafe { cls.methods().as_slice_unchecked() };
    let fn_ptr = &methods.get(method_idx as usize)?.value;
    let p = unsafe { fn_ptr.as_ref().entry.as_ptr().as_ptr().cast_const() };
    Some(unsafe { core::mem::transmute::<*const u8, CleanupFn>(p) })
}

pub const TAG_OBJ_STRING: TruncatedTypeTag = TruncatedTypeTag::from_raw(7);
pub const TAG_OBJ_ARRAY: TruncatedTypeTag = TruncatedTypeTag::from_raw(8);
pub const TAG_OBJ_MAP: TruncatedTypeTag = TruncatedTypeTag::from_raw(9);
pub const TAG_OBJ_BYTES: TruncatedTypeTag = TruncatedTypeTag::from_raw(10);
pub const TAG_OBJ_BIGINT: TruncatedTypeTag = TruncatedTypeTag::from_raw(11);
pub const TAG_OBJ_TUPLE: TruncatedTypeTag = TruncatedTypeTag::from_raw(12);
pub const TAG_OBJ_FUTURE: TruncatedTypeTag = TruncatedTypeTag::from_raw(13);
pub const TAG_OBJ_FUNCTION: TruncatedTypeTag = TruncatedTypeTag::from_raw(14);
pub const TAG_OBJ_TYPE: TruncatedTypeTag = TruncatedTypeTag::from_raw(15);
pub const TAG_OBJ_CELL: TruncatedTypeTag = TruncatedTypeTag::from_raw(16);
pub const TAG_OBJ_GENERIC: TruncatedTypeTag = TruncatedTypeTag::from_raw(17);

pub const TYPE_ID_MASK: u64 = 0xFFFF_FFFF;
const _: () =
    assert!((Value::int(0).to_words()[0] & TYPE_ID_MASK) == TruncatedTypeTag::INT.raw() as u64);
const _: () = assert!((Value::NULL.with_panic().to_words()[0] & TYPE_ID_MASK) == 0);

pub const PANIC_BIT: u64 = (ValueHeaderFlags::IS_PANIC.bits() as u64) << 56;
const _: () = assert!(Value::NULL.with_panic().to_words()[0] == PANIC_BIT);

#[inline]
pub const fn value_from_parts(header: u64, payload: u64) -> Value {
    unsafe { Value::from_words([header, payload]) }
}

#[inline]
pub const fn value_to_parts(val: Value) -> (u64, u64) {
    let [h, p] = val.to_words();
    (h, p)
}

#[inline]
pub const fn value_raw_payload(val: Value) -> u64 {
    val.to_words()[1]
}

#[inline]
pub fn value_as_raw_ptr(val: Value) -> *mut u8 {
    val.as_ptr()
        .map_or(ptr::null_mut(), |p| p.addr().as_ptr().cast::<u8>())
}

#[inline]
pub unsafe fn value_layout(val: Value) -> Option<ObjectLayout> {
    let obj = val.as_ptr()?;
    Some(unsafe { obj.as_ref().layout() })
}

#[inline]
pub unsafe fn enum_variant_to_value(ev: ThinPtr<EnumVariantObject>) -> Value {
    let tag = truncate_enum_tag(unsafe { ev.as_ref().type_tag });
    unsafe { Value::object(tag, ev.cast::<Object>()) }
}

#[inline]
pub unsafe fn object_to_value(obj: ThinPtr<Object>) -> Value {
    let layout = unsafe { obj.as_ref().layout() };
    match layout {
        ObjectLayout::Instance => unsafe { instance_to_value(obj.cast::<InstanceObject>()) },
        ObjectLayout::RustInstance => unsafe {
            rust_instance_to_value(obj.cast::<RustInstanceObject>())
        },
        ObjectLayout::EnumVariant => unsafe {
            enum_variant_to_value(obj.cast::<EnumVariantObject>())
        },
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => unsafe {
            Value::object(TAG_OBJ_STRING, obj)
        },
        ObjectLayout::Array => unsafe { Value::object(TAG_OBJ_ARRAY, obj) },
        ObjectLayout::Map => unsafe { Value::object(TAG_OBJ_MAP, obj) },
        ObjectLayout::Bytes => unsafe { Value::object(TAG_OBJ_BYTES, obj) },
        ObjectLayout::BigInt => unsafe { Value::object(TAG_OBJ_BIGINT, obj) },
        ObjectLayout::Tuple => unsafe { Value::object(TAG_OBJ_TUPLE, obj) },
        ObjectLayout::Future => unsafe { Value::object(TAG_OBJ_FUTURE, obj) },
        ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::HostClosure => unsafe { Value::object(TAG_OBJ_FUNCTION, obj) },
        ObjectLayout::Type => unsafe { Value::object(TAG_OBJ_TYPE, obj) },
        ObjectLayout::Cell => unsafe { Value::object(TAG_OBJ_CELL, obj) },
        _ => unsafe { Value::object(TAG_OBJ_GENERIC, obj) },
    }
}

#[inline]
pub const fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

#[inline]
pub const unsafe fn array_storage_data_ptr(raw: *mut u8) -> *mut bex2_heap_types::SharedValue {
    unsafe { raw.add(bex2_heap::ARRAY_STORAGE_DATA_OFFSET).cast() }
}

#[inline]
pub unsafe fn array_storage_data(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
    len: usize,
) -> &[bex2_heap_types::SharedValue] {
    let ptr = unsafe { raw.add(bex2_heap::ARRAY_STORAGE_DATA_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

#[inline]
pub const unsafe fn instance_slots_ptr(raw: *mut u8) -> *mut bex2_heap_types::SharedValue {
    unsafe { raw.add(bex2_heap::INSTANCE_SLOTS_OFFSET).cast() }
}

#[inline]
pub unsafe fn instance_slots(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
) -> &[bex2_heap_types::SharedValue] {
    let inst = unsafe {
        ThinPtr::<InstanceObject>::from_addr(ptr::NonNull::new_unchecked(raw.cast_mut().cast()))
            .as_ref()
    };
    let total = usize::from(*inst.type_args()) + usize::from(*inst.fields());
    let ptr = unsafe { raw.add(bex2_heap::INSTANCE_SLOTS_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, total) }
}

#[inline]
pub const unsafe fn map_entries_records_ptr(raw: *mut u8) -> *mut bex2_heap_types::MapRecord {
    unsafe { raw.add(bex2_heap::MAP_ENTRIES_RECORDS_OFFSET).cast() }
}

#[inline]
pub unsafe fn map_entries_records(
    _no_gc: bex2_heap::NoGc<'_>,
    raw: *const u8,
    len: usize,
) -> &[bex2_heap_types::MapRecord] {
    let ptr = unsafe { raw.add(bex2_heap::MAP_ENTRIES_RECORDS_OFFSET).cast() };
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

#[inline]
pub const unsafe fn map_index_slots_ptr(raw: *mut u8) -> *mut u64 {
    unsafe { raw.add(bex2_heap::MAP_INDEX_SLOTS_OFFSET).cast() }
}

#[inline]
pub const unsafe fn map_entries_hashes_ptr_raw(raw: *mut u8, capacity: usize) -> *mut u32 {
    unsafe {
        raw.add(bex2_heap::map_entries_hashes_offset(capacity))
            .cast()
    }
}

#[inline]
pub const unsafe fn tuple_data_ptr(raw: *mut u8) -> *mut bex2_heap_types::TupleSlot {
    unsafe { raw.add(bex2_heap::TUPLE_DATA_OFFSET).cast() }
}

#[inline]
pub const unsafe fn bigint_limbs_ptr(raw: *mut u8) -> *mut u64 {
    unsafe { raw.add(bex2_heap::BIGINT_LIMBS_OFFSET).cast() }
}

#[inline]
pub const unsafe fn closure_captures_ptr(raw: *mut u8) -> *mut bex2_heap_types::ClosureCapture {
    unsafe { raw.add(bex2_heap::CLOSURE_CAPTURES_OFFSET).cast() }
}

#[inline]
pub const unsafe fn bound_method_type_args_ptr(raw: *mut u8) -> *mut ThinPtr<TypeObject> {
    unsafe { raw.add(bex2_heap::BOUND_METHOD_TYPE_ARGS_OFFSET).cast() }
}

#[inline]
pub fn small_string_as_str(s: &SmallStringObject) -> &str {
    let len = usize::from(s.len).min(SmallStringObject::MAX_LEN);
    unsafe { core::str::from_utf8_unchecked(&s.text[..len]) }
}

#[inline]
pub fn string_object_as_str(s: &StringObject) -> &str {
    s.text.as_deref().unwrap_or("")
}

#[inline]
pub fn string_slice_as_str(ss: &StringSliceObject) -> &str {
    let full = ss.text.as_deref().unwrap_or("");
    let start = ss.offset as usize;
    let end = start.saturating_add(ss.byte_len as usize);
    full.get(start..end).unwrap_or("")
}

#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportedParam {
    pub name_ptr: AbiPtr<u8>,
    pub name_len: u64,
    pub ty: AbiPtr<TypeObject>,
    pub has_default: u8,
    pub _pad: [u8; 7],
}

unsafe impl Sync for ExportedParam {}

#[repr(C)]
pub struct ExportedFunc {
    pub name_ptr: AbiPtr<u8>,
    pub name_len: u64,
    pub doc_ptr: AbiPtr<u8>,
    pub doc_len: u64,
    pub trampoline: AbiFn<TrampolineFn>,
    pub params_ptr: AbiPtr<ExportedParam>,
    pub param_count: u64,
    pub return_ty: AbiPtr<TypeObject>,
}

unsafe impl Sync for ExportedFunc {}

#[repr(C)]
pub struct ExportedType {
    pub name_ptr: AbiPtr<u8>,
    pub name_len: u64,
    pub ty: AbiPtr<TypeObject>,
}

unsafe impl Sync for ExportedType {}

#[repr(C)]
pub struct ExportedGlobal {
    pub name_ptr: AbiPtr<u8>,
    pub name_len: u64,
    pub slot_index: u64,
    pub ty: AbiPtr<TypeObject>,
}

unsafe impl Sync for ExportedGlobal {}

#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct ExportTable {
    pub version: u32,
    pub _pad: u32,
    pub funcs_ptr: AbiPtr<ExportedFunc>,
    pub func_count: u64,
    pub types_ptr: AbiPtr<ExportedType>,
    pub type_count: u64,
    pub globals_ptr: AbiPtr<ExportedGlobal>,
    pub global_count: u64,
}

unsafe impl Sync for ExportTable {}

#[repr(C)]
pub struct PackTarget {
    pub subcommand_ptr: AbiPtr<u8>,
    pub subcommand_len: u64,
    pub func_index: u64,
}

unsafe impl Sync for PackTarget {}

#[repr(C)]
#[expect(clippy::pub_underscore_fields)]
pub struct PackDispatch {
    pub mode: u32,
    pub _pad: u32,
    pub program_name_ptr: AbiPtr<u8>,
    pub program_name_len: u64,
    pub targets_ptr: AbiPtr<PackTarget>,
    pub target_count: u64,
}

unsafe impl Sync for PackDispatch {}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnwindEntry {
    pub call_ret_pc: AbiUsize,
    pub handler_pc: AbiUsize,
}

#[repr(C)]
pub struct UnwindTable {
    pub entries_ptr: AbiPtr<UnwindEntry>,
    pub entry_count: u64,
}

unsafe impl Sync for UnwindTable {}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompiledFnSymbol {
    pub start_pc: AbiUsize,
    pub code_size: u32,
    pub name_len: u32,
    pub name_ptr: AbiPtr<u8>,
}

unsafe impl Sync for CompiledFnSymbol {}
unsafe impl Send for CompiledFnSymbol {}

pub const COMPILED_FN_SYMBOL_START_PC_OFFSET: usize = offset_of!(CompiledFnSymbol, start_pc);
pub const COMPILED_FN_SYMBOL_CODE_SIZE_OFFSET: usize = offset_of!(CompiledFnSymbol, code_size);
pub const COMPILED_FN_SYMBOL_NAME_LEN_OFFSET: usize = offset_of!(CompiledFnSymbol, name_len);
pub const COMPILED_FN_SYMBOL_NAME_PTR_OFFSET: usize = offset_of!(CompiledFnSymbol, name_ptr);
pub const COMPILED_FN_SYMBOL_SIZE: usize = size_of::<CompiledFnSymbol>();

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(COMPILED_FN_SYMBOL_START_PC_OFFSET == 0);
    assert!(COMPILED_FN_SYMBOL_CODE_SIZE_OFFSET == 8);
    assert!(COMPILED_FN_SYMBOL_NAME_LEN_OFFSET == 12);
    assert!(COMPILED_FN_SYMBOL_NAME_PTR_OFFSET == 16);
    assert!(COMPILED_FN_SYMBOL_SIZE == 24);
};

pub const EXPORTED_PARAM_NAME_PTR_OFFSET: usize = offset_of!(ExportedParam, name_ptr);
pub const EXPORTED_PARAM_NAME_LEN_OFFSET: usize = offset_of!(ExportedParam, name_len);
pub const EXPORTED_PARAM_TY_OFFSET: usize = offset_of!(ExportedParam, ty);
pub const EXPORTED_PARAM_HAS_DEFAULT_OFFSET: usize = offset_of!(ExportedParam, has_default);
pub const EXPORTED_PARAM_SIZE: usize = size_of::<ExportedParam>();

const _: () = assert!(EXPORTED_PARAM_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_PARAM_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_PARAM_TY_OFFSET == 16);
const _: () = assert!(EXPORTED_PARAM_HAS_DEFAULT_OFFSET == 24);
const _: () = assert!(EXPORTED_PARAM_SIZE == 32);

pub const EXPORTED_FUNC_NAME_PTR_OFFSET: usize = offset_of!(ExportedFunc, name_ptr);
pub const EXPORTED_FUNC_NAME_LEN_OFFSET: usize = offset_of!(ExportedFunc, name_len);
pub const EXPORTED_FUNC_DOC_PTR_OFFSET: usize = offset_of!(ExportedFunc, doc_ptr);
pub const EXPORTED_FUNC_DOC_LEN_OFFSET: usize = offset_of!(ExportedFunc, doc_len);
pub const EXPORTED_FUNC_TRAMPOLINE_OFFSET: usize = offset_of!(ExportedFunc, trampoline);
pub const EXPORTED_FUNC_PARAMS_PTR_OFFSET: usize = offset_of!(ExportedFunc, params_ptr);
pub const EXPORTED_FUNC_PARAM_COUNT_OFFSET: usize = offset_of!(ExportedFunc, param_count);
pub const EXPORTED_FUNC_RETURN_TY_OFFSET: usize = offset_of!(ExportedFunc, return_ty);
pub const EXPORTED_FUNC_SIZE: usize = size_of::<ExportedFunc>();

const _: () = assert!(EXPORTED_FUNC_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_FUNC_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_FUNC_DOC_PTR_OFFSET == 16);
const _: () = assert!(EXPORTED_FUNC_DOC_LEN_OFFSET == 24);
const _: () = assert!(EXPORTED_FUNC_TRAMPOLINE_OFFSET == 32);
const _: () = assert!(EXPORTED_FUNC_PARAMS_PTR_OFFSET == 40);
const _: () = assert!(EXPORTED_FUNC_PARAM_COUNT_OFFSET == 48);
const _: () = assert!(EXPORTED_FUNC_RETURN_TY_OFFSET == 56);
const _: () = assert!(EXPORTED_FUNC_SIZE == 64);

pub const EXPORTED_TYPE_NAME_PTR_OFFSET: usize = offset_of!(ExportedType, name_ptr);
pub const EXPORTED_TYPE_NAME_LEN_OFFSET: usize = offset_of!(ExportedType, name_len);
pub const EXPORTED_TYPE_TY_OFFSET: usize = offset_of!(ExportedType, ty);
pub const EXPORTED_TYPE_SIZE: usize = size_of::<ExportedType>();

const _: () = assert!(EXPORTED_TYPE_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_TYPE_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_TYPE_TY_OFFSET == 16);
const _: () = assert!(EXPORTED_TYPE_SIZE == 24);

pub const EXPORTED_GLOBAL_NAME_PTR_OFFSET: usize = offset_of!(ExportedGlobal, name_ptr);
pub const EXPORTED_GLOBAL_NAME_LEN_OFFSET: usize = offset_of!(ExportedGlobal, name_len);
pub const EXPORTED_GLOBAL_SLOT_INDEX_OFFSET: usize = offset_of!(ExportedGlobal, slot_index);
pub const EXPORTED_GLOBAL_TY_OFFSET: usize = offset_of!(ExportedGlobal, ty);
pub const EXPORTED_GLOBAL_SIZE: usize = size_of::<ExportedGlobal>();

const _: () = assert!(EXPORTED_GLOBAL_NAME_PTR_OFFSET == 0);
const _: () = assert!(EXPORTED_GLOBAL_NAME_LEN_OFFSET == 8);
const _: () = assert!(EXPORTED_GLOBAL_SLOT_INDEX_OFFSET == 16);
const _: () = assert!(EXPORTED_GLOBAL_TY_OFFSET == 24);
const _: () = assert!(EXPORTED_GLOBAL_SIZE == 32);

pub const EXPORT_TABLE_VERSION_OFFSET: usize = offset_of!(ExportTable, version);
pub const EXPORT_TABLE_FUNCS_PTR_OFFSET: usize = offset_of!(ExportTable, funcs_ptr);
pub const EXPORT_TABLE_FUNC_COUNT_OFFSET: usize = offset_of!(ExportTable, func_count);
pub const EXPORT_TABLE_TYPES_PTR_OFFSET: usize = offset_of!(ExportTable, types_ptr);
pub const EXPORT_TABLE_TYPE_COUNT_OFFSET: usize = offset_of!(ExportTable, type_count);
pub const EXPORT_TABLE_GLOBALS_PTR_OFFSET: usize = offset_of!(ExportTable, globals_ptr);
pub const EXPORT_TABLE_GLOBAL_COUNT_OFFSET: usize = offset_of!(ExportTable, global_count);
pub const EXPORT_TABLE_SIZE: usize = size_of::<ExportTable>();

const _: () = assert!(EXPORT_TABLE_VERSION_OFFSET == 0);
const _: () = assert!(EXPORT_TABLE_FUNCS_PTR_OFFSET == 8);
const _: () = assert!(EXPORT_TABLE_FUNC_COUNT_OFFSET == 16);
const _: () = assert!(EXPORT_TABLE_TYPES_PTR_OFFSET == 24);
const _: () = assert!(EXPORT_TABLE_TYPE_COUNT_OFFSET == 32);
const _: () = assert!(EXPORT_TABLE_GLOBALS_PTR_OFFSET == 40);
const _: () = assert!(EXPORT_TABLE_GLOBAL_COUNT_OFFSET == 48);
const _: () = assert!(EXPORT_TABLE_SIZE == 56);

pub const PACK_TARGET_SUBCOMMAND_PTR_OFFSET: usize = offset_of!(PackTarget, subcommand_ptr);
pub const PACK_TARGET_SUBCOMMAND_LEN_OFFSET: usize = offset_of!(PackTarget, subcommand_len);
pub const PACK_TARGET_FUNC_INDEX_OFFSET: usize = offset_of!(PackTarget, func_index);
pub const PACK_TARGET_SIZE: usize = size_of::<PackTarget>();

const _: () = assert!(PACK_TARGET_SUBCOMMAND_PTR_OFFSET == 0);
const _: () = assert!(PACK_TARGET_SUBCOMMAND_LEN_OFFSET == 8);
const _: () = assert!(PACK_TARGET_FUNC_INDEX_OFFSET == 16);
const _: () = assert!(PACK_TARGET_SIZE == 24);

pub const PACK_DISPATCH_MODE_OFFSET: usize = offset_of!(PackDispatch, mode);
pub const PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET: usize = offset_of!(PackDispatch, program_name_ptr);
pub const PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET: usize = offset_of!(PackDispatch, program_name_len);
pub const PACK_DISPATCH_TARGETS_PTR_OFFSET: usize = offset_of!(PackDispatch, targets_ptr);
pub const PACK_DISPATCH_TARGET_COUNT_OFFSET: usize = offset_of!(PackDispatch, target_count);
pub const PACK_DISPATCH_SIZE: usize = size_of::<PackDispatch>();

const _: () = assert!(PACK_DISPATCH_MODE_OFFSET == 0);
const _: () = assert!(PACK_DISPATCH_PROGRAM_NAME_PTR_OFFSET == 8);
const _: () = assert!(PACK_DISPATCH_PROGRAM_NAME_LEN_OFFSET == 16);
const _: () = assert!(PACK_DISPATCH_TARGETS_PTR_OFFSET == 24);
const _: () = assert!(PACK_DISPATCH_TARGET_COUNT_OFFSET == 32);
const _: () = assert!(PACK_DISPATCH_SIZE == 40);

pub const UNWIND_ENTRY_CALL_RET_PC_OFFSET: usize = offset_of!(UnwindEntry, call_ret_pc);
pub const UNWIND_ENTRY_HANDLER_PC_OFFSET: usize = offset_of!(UnwindEntry, handler_pc);
pub const UNWIND_ENTRY_SIZE: usize = size_of::<UnwindEntry>();

const _: () = assert!(UNWIND_ENTRY_CALL_RET_PC_OFFSET == 0);
const _: () = assert!(UNWIND_ENTRY_HANDLER_PC_OFFSET == 8);
const _: () = assert!(UNWIND_ENTRY_SIZE == 16);

pub const UNWIND_TABLE_ENTRIES_PTR_OFFSET: usize = offset_of!(UnwindTable, entries_ptr);
pub const UNWIND_TABLE_ENTRY_COUNT_OFFSET: usize = offset_of!(UnwindTable, entry_count);
pub const UNWIND_TABLE_SIZE: usize = size_of::<UnwindTable>();

const _: () = assert!(UNWIND_TABLE_ENTRIES_PTR_OFFSET == 0);
const _: () = assert!(UNWIND_TABLE_ENTRY_COUNT_OFFSET == 8);
const _: () = assert!(UNWIND_TABLE_SIZE == 16);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BigintOp {
    Add = 0,
    Sub = 1,
    Mul = 2,
    Div = 3,
    Mod = 4,
    BitAnd = 5,
    BitOr = 6,
    BitXor = 7,
    Shl = 8,
    Shr = 9,
}

impl BigintOp {
    #[inline]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Add),
            1 => Some(Self::Sub),
            2 => Some(Self::Mul),
            3 => Some(Self::Div),
            4 => Some(Self::Mod),
            5 => Some(Self::BitAnd),
            6 => Some(Self::BitOr),
            7 => Some(Self::BitXor),
            8 => Some(Self::Shl),
            9 => Some(Self::Shr),
            _ => None,
        }
    }
}

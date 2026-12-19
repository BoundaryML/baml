use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use bex_vm_types::{
    AllocDebt, ClassLayout, HeapPtr, InstanceRef, Meter, OBJECT_CELL_WORDS, Object, RealizedTy,
    TypeHead, Value,
    types::{Array, Map, TypeValue, Variant},
};
use indexmap::IndexMap;

use crate::BexHeap;

pub(crate) const FIRST_BLOCK_WORDS: usize = 32 * OBJECT_CELL_WORDS;

pub(crate) const MAX_BLOCK_WORDS: usize = 1024 * OBJECT_CELL_WORDS;

#[derive(Clone, Copy)]
struct CellBlock {
    next: *mut AtomicU64,
    end: *mut AtomicU64,
}

impl CellBlock {
    const EMPTY: Self = Self {
        next: std::ptr::null_mut(),
        end: std::ptr::null_mut(),
    };

    fn words_left(self) -> usize {
        (self.end.addr() - self.next.addr()) / size_of::<u64>()
    }
}

#[allow(unsafe_code)]
unsafe impl Send for CellBlock {}

pub const SETTLE_QUANTUM: isize = 64 * 1024;

pub struct Tlab {
    cells: CellBlock,
    next_block_words: usize,

    heap: Arc<BexHeap>,

    debt: AllocDebt,

    debt_epoch: usize,

    budget_crossed: bool,
}

impl Tlab {
    pub fn new(heap: Arc<BexHeap>) -> Self {
        let mut tlab = Self::new_empty(heap);
        tlab.refill_cells(0);
        tlab
    }

    pub fn new_empty(heap: Arc<BexHeap>) -> Self {
        Self {
            cells: CellBlock::EMPTY,
            next_block_words: 0,
            debt: AllocDebt::new(),
            debt_epoch: heap.gc_budget().full_collections,
            budget_crossed: false,
            heap,
        }
    }

    fn charge(&mut self, obj: &mut Object) {
        let mut charge = Meter::charge();
        obj.measure(&mut charge);
        self.debt.grow(charge.total());
        if self.debt.balance().unsigned_abs() >= SETTLE_QUANTUM.unsigned_abs() {
            self.flush_alloc_debt();
        }
    }

    #[inline]
    pub fn alloc(&mut self, mut obj: Object) -> HeapPtr {
        assert!(
            !matches!(obj, Object::Instance),
            "an instance is allocated as a cell"
        );
        debug_assert!(
            !matches!(obj, Object::Float(f) if Value::try_inline_float(f).is_some()),
            "a float with an inline encoding must not be boxed; use float_value"
        );
        debug_assert!(
            !matches!(obj, Object::Int(i) if Value::fits_inline(i)),
            "an int with an inline encoding must not be boxed; use int_value"
        );
        unsafe { debug_assert_rust_instance_fits(&obj) };
        let finalizable = unsafe { BexHeap::needs_finalizer_registration(&obj) };
        self.charge(&mut obj);
        let cell = self.alloc_cell(OBJECT_CELL_WORDS);

        let ptr = unsafe {
            self.heap
                .make_heap_ptr(crate::cell_space::write_object_cell(cell, obj))
        };
        if finalizable {
            self.heap.register_finalizable(ptr);
        }
        ptr
    }

    pub fn alloc_function(
        &mut self,
        mut function: Box<bex_vm_types::Function>,
    ) -> Result<HeapPtr, btel_types::FunctionIdExhausted> {
        function.telemetry_function_id = Some(self.heap.functions.allocate_id()?);
        function.telemetry_registration = btel_types::FunctionRegistration::default();
        Ok(self.alloc(Object::Function(function)))
    }

    pub fn reserve(&mut self) -> Reservation {
        Reservation {
            ptr: self.alloc(Object::Tombstone),
        }
    }

    pub unsafe fn publish(&mut self, reservation: Reservation, mut obj: Object) -> HeapPtr {
        self.charge(&mut obj);
        unsafe { debug_assert_rust_instance_fits(&obj) };
        let finalizable = crate::Finalizable::of(&obj);
        let ptr = reservation.ptr;
        let slot = unsafe { ptr.get_mut() };
        debug_assert!(
            matches!(slot, Object::Tombstone),
            "a reserved slot is published once"
        );
        *slot = obj;
        self.heap
            .note_rewrite(crate::Finalizable::Neither, finalizable);
        ptr
    }

    pub unsafe fn publish_function(
        &mut self,
        reservation: Reservation,
        mut function: Box<bex_vm_types::Function>,
    ) -> Result<HeapPtr, btel_types::FunctionIdExhausted> {
        function.telemetry_function_id = Some(self.heap.functions.allocate_id()?);
        function.telemetry_registration = btel_types::FunctionRegistration::default();
        Ok(unsafe { self.publish(reservation, Object::Function(function)) })
    }

    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn float_value(&mut self, f: f64) -> Value {
        match Value::try_inline_float(f) {
            Some(v) => v,
            None => self.box_float(f),
        }
    }

    #[cold]
    #[inline(never)]
    fn box_float(&mut self, f: f64) -> Value {
        Value::object(self.alloc(Object::Float(f)))
    }

    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn int_value(&mut self, i: i64) -> Value {
        match Value::try_inline_int(i) {
            Some(v) => v,
            None => self.box_int(i),
        }
    }

    #[cold]
    #[inline(never)]
    fn box_int(&mut self, i: i64) -> Value {
        Value::object(self.alloc(Object::Int(i)))
    }

    #[inline]
    pub fn alloc_string(&mut self, s: impl Into<bex_str::BexStr>) -> HeapPtr {
        self.alloc(Object::String(s.into()))
    }

    #[inline]
    pub fn alloc_array(
        &mut self,
        element_ty: bex_vm_types::RealizedTy,
        values: Vec<Value>,
    ) -> HeapPtr {
        self.alloc(Object::Array(Array::new(element_ty, values)))
    }

    #[inline]
    pub fn alloc_tuple(&mut self, tuple: bex_vm_types::Tuple) -> HeapPtr {
        self.alloc(Object::Tuple(tuple))
    }

    #[inline]
    pub fn alloc_map(
        &mut self,
        key_ty: bex_vm_types::RealizedTy,
        value_ty: bex_vm_types::RealizedTy,
        values: IndexMap<bex_str::BexStr, Value>,
    ) -> HeapPtr {
        let values =
            bex_vm_types::MapData::from_hashed_entries(values.into_iter().map(|(key, value)| {
                let hash = bex_vm_types::map_string_hash(&key);
                (hash, Value::object(self.alloc_string(key)), value)
            }));
        self.alloc(Object::Map(Map::new(key_ty, value_ty, values)))
    }

    #[inline]
    pub fn alloc_instance(&mut self, class: HeapPtr, fields: Vec<Value>) -> HeapPtr {
        self.alloc_instance_with_type_args(class, Box::new([]), fields)
    }

    pub fn alloc_instance_with_type_args(
        &mut self,
        class: HeapPtr,
        type_args: Box<[RealizedTy]>,
        fields: Vec<Value>,
    ) -> HeapPtr {
        let instance = self.alloc_instance_zeroed(class, type_args);
        assert_eq!(fields.len(), instance.field_len(), "fields for {class:?}");
        for (field, value) in fields.into_iter().enumerate() {
            if let Err(mismatch) = instance.store_relaxed(field, value) {
                panic!("building an instance of {class:?}: {mismatch:?}");
            }
        }
        self.instance_ptr(instance)
    }

    pub fn alloc_instance_zeroed(
        &mut self,
        class: HeapPtr,
        type_args: Box<[RealizedTy]>,
    ) -> InstanceRef {
        let Object::Class(declaration) = (unsafe { class.get() }) else {
            panic!("instantiating {class:?}, which is not a class");
        };
        let layout = ClassLayout::of(declaration);
        let type_args = match layout.type_args_slot() {
            Some(slot) if !type_args.is_empty() => {
                let head = TypeHead::new(class, declaration.type_tag);
                let ty = TypeValue::new(RealizedTy::Class(head, type_args));
                Some((slot, Value::object(self.alloc_type(ty))))
            }
            _ => None,
        };
        let instance = unsafe { InstanceRef::from_cell(self.alloc_cell(layout.words())) };
        unsafe { instance.set_class(class) };
        if let Some((slot, value)) = type_args {
            unsafe { instance.set_slot_value(slot, value) };
        }
        if declaration.cleanup.is_some() {
            self.heap.register_finalizable(self.instance_ptr(instance));
        }
        instance
    }

    #[inline(always)]
    pub unsafe fn alloc_plain_instance<const N: usize>(
        &mut self,
        class: HeapPtr,
        words: [u64; N],
    ) -> HeapPtr {
        #[cfg(debug_assertions)]
        {
            let Object::Class(declaration) = (unsafe { class.get() }) else {
                panic!("instantiating {class:?}, which is not a class");
            };
            let layout = ClassLayout::of(declaration);
            debug_assert_eq!(layout.words(), N + 1, "fields for {class:?}");
            debug_assert!(layout.type_args_slot().is_none() && declaration.cleanup.is_none());
        }
        let instance = unsafe { InstanceRef::from_cell(self.alloc_cell(N + 1)) };
        unsafe { instance.set_class(class) };
        for (slot, word) in (1..).zip(words) {
            unsafe { instance.word(slot) }.store(word, Ordering::Relaxed);
        }
        self.instance_ptr(instance)
    }

    pub fn instance_ptr(&self, instance: InstanceRef) -> HeapPtr {
        unsafe { self.heap.make_heap_ptr(instance.ptr().as_ptr()) }
    }

    #[inline]
    fn alloc_cell(&mut self, words: usize) -> *mut AtomicU64 {
        #[cfg(feature = "gc_profiling")]
        self.heap.record_alloc();
        if self.cells.words_left() < words {
            self.refill_cells(words);
        }
        let cell = self.cells.next;
        self.cells.next = self.cells.next.wrapping_add(words);
        cell
    }

    #[cold]
    fn refill_cells(&mut self, words: usize) {
        let block = if self.next_block_words == 0 {
            FIRST_BLOCK_WORDS
        } else {
            self.next_block_words
        };
        self.next_block_words = if self.next_block_words == 0 {
            block
        } else {
            (block * 2).min(MAX_BLOCK_WORDS)
        };
        let words = words.max(block);
        let (next, crossed) = self.heap.alloc_cell_block(words, self.debt.take());
        self.budget_crossed |= crossed;
        self.cells = CellBlock {
            next,
            end: next.wrapping_add(words),
        };
    }

    #[inline]
    pub fn alloc_variant(&mut self, enm: HeapPtr, index: usize) -> HeapPtr {
        self.alloc(Object::Variant(Variant { enm, index }))
    }

    #[inline]
    pub fn alloc_uint8array(&mut self, data: Vec<u8>) -> HeapPtr {
        self.alloc(Object::Uint8Array(data.into()))
    }

    #[inline]
    pub fn alloc_bigint(&mut self, value: num_bigint::BigInt) -> HeapPtr {
        self.alloc(Object::Bigint(Arc::new(value)))
    }

    #[inline]
    pub fn alloc_type(&mut self, tv: bex_vm_types::types::TypeValue) -> HeapPtr {
        self.alloc(Object::Type(Box::new(tv)))
    }

    #[inline]
    pub fn alloc_future(&mut self, future: bex_vm_types::Future) -> HeapPtr {
        self.alloc(Object::Future(future))
    }

    #[inline]
    pub fn alloc_bound_method(&mut self, method: bex_vm_types::BoundMethod) -> HeapPtr {
        self.alloc(Object::BoundMethod(method))
    }
}

impl Tlab {
    pub fn remaining(&self) -> usize {
        self.cells.words_left()
    }

    pub fn heap(&self) -> &Arc<BexHeap> {
        &self.heap
    }

    pub fn invalidate(&mut self) {
        self.cells = CellBlock::EMPTY;
        let full_collections = self.heap.gc_budget().full_collections;
        if full_collections != self.debt_epoch {
            self.debt.take();
            self.debt_epoch = full_collections;
            self.budget_crossed = false;
        }
    }

    pub fn alloc_debt(&self) -> &AllocDebt {
        &self.debt
    }

    pub fn flush_alloc_debt(&mut self) {
        let balance = self.debt.take();
        self.budget_crossed |= self.heap.gc_policy.adjust(balance);
    }

    pub fn take_budget_crossed(&mut self) -> bool {
        std::mem::take(&mut self.budget_crossed)
    }

    pub fn is_valid(&self) -> bool {
        self.cells.words_left() > 0
    }

    pub unsafe fn get_object(&self, idx: HeapPtr) -> &Object {
        unsafe { self.heap.get_object(idx) }
    }
}

impl Drop for Tlab {
    fn drop(&mut self) {
        self.flush_alloc_debt();
    }
}

impl std::fmt::Debug for Tlab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tlab")
            .field("remaining", &self.remaining())
            .finish_non_exhaustive()
    }
}

#[must_use = "a reserved slot holds a tombstone until it is published"]
pub struct Reservation {
    ptr: HeapPtr,
}

impl Reservation {
    #[inline]
    pub fn ptr(&self) -> HeapPtr {
        self.ptr
    }
}

pub trait TlabHolder {
    fn tlab(&self) -> &Tlab;
    fn tlab_mut(&mut self) -> &mut Tlab;

    fn alloc(&mut self, obj: Object) -> HeapPtr {
        self.tlab_mut().alloc(obj)
    }

    fn float_value(&mut self, f: f64) -> Value {
        self.tlab_mut().float_value(f)
    }

    fn int_value(&mut self, i: i64) -> Value {
        self.tlab_mut().int_value(i)
    }

    fn alloc_string(&mut self, s: impl Into<bex_str::BexStr>) -> HeapPtr {
        self.tlab_mut().alloc_string(s)
    }

    fn alloc_array(&mut self, element_ty: bex_vm_types::RealizedTy, values: Vec<Value>) -> HeapPtr {
        self.tlab_mut().alloc_array(element_ty, values)
    }

    fn alloc_map(
        &mut self,
        key_ty: bex_vm_types::RealizedTy,
        value_ty: bex_vm_types::RealizedTy,
        values: IndexMap<bex_str::BexStr, Value>,
    ) -> HeapPtr {
        self.tlab_mut().alloc_map(key_ty, value_ty, values)
    }

    fn alloc_tuple(&mut self, tuple: bex_vm_types::Tuple) -> HeapPtr {
        self.tlab_mut().alloc_tuple(tuple)
    }

    fn alloc_instance(&mut self, class: HeapPtr, fields: Vec<Value>) -> HeapPtr {
        self.tlab_mut().alloc_instance(class, fields)
    }

    fn alloc_variant(&mut self, enm: HeapPtr, index: usize) -> HeapPtr {
        self.tlab_mut().alloc_variant(enm, index)
    }

    fn alloc_uint8array(&mut self, data: Vec<u8>) -> HeapPtr {
        self.tlab_mut().alloc_uint8array(data)
    }

    fn alloc_bigint(&mut self, value: num_bigint::BigInt) -> HeapPtr {
        self.tlab_mut().alloc_bigint(value)
    }

    fn alloc_type(&mut self, tv: bex_vm_types::types::TypeValue) -> HeapPtr {
        self.tlab_mut().alloc_type(tv)
    }

    fn alloc_future(&mut self, future: bex_vm_types::Future) -> HeapPtr {
        self.tlab_mut().alloc_future(future)
    }

    fn alloc_bound_method(&mut self, method: bex_vm_types::BoundMethod) -> HeapPtr {
        self.tlab_mut().alloc_bound_method(method)
    }
}

#[inline]
unsafe fn debug_assert_rust_instance_fits(object: &Object) {
    if cfg!(debug_assertions)
        && let Object::RustInstance(instance) = object
    {
        let Object::Class(class) = (unsafe { instance.class.get() }) else {
            panic!("a `rust class` instance's class pointer names no class")
        };
        assert!(
            instance.fits(class),
            "a `{}` instance holds a {:?} payload at {} type argument(s), which its class \
             does not declare",
            class.path,
            instance.payload.kind(),
            instance.class_type_args.len(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tlab_alloc_single() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from("hello")));
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_alloc_multiple() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        for i in 0..10 {
            let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!("obj{i}"))));
        }
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - 10 * OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_refill() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let per_block = FIRST_BLOCK_WORDS / OBJECT_CELL_WORDS;
        for i in 0..per_block {
            let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!("obj{i}"))));
        }
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS % OBJECT_CELL_WORDS);

        let _ptr = tlab.alloc(Object::String(bex_str::BexStr::from("next")));
        assert_eq!(tlab.remaining(), FIRST_BLOCK_WORDS - OBJECT_CELL_WORDS);
    }

    #[test]
    fn test_tlab_with_compile_time_objects() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from("runtime")));
        assert!(
            !heap.is_compile_time_ptr(ptr),
            "runtime allocation must not overlap compile-time objects"
        );
    }

    #[test]
    fn test_multiple_tlabs_no_overlap() {
        let heap = BexHeap::new(vec![]);
        let heap2 = Arc::clone(&heap);

        let mut tlab1 = Tlab::new(Arc::clone(&heap));
        let mut tlab2 = Tlab::new(heap2);

        let ptr1 = tlab1.alloc(Object::String(bex_str::BexStr::from("from_tlab1")));
        let ptr2 = tlab2.alloc(Object::String(bex_str::BexStr::from("from_tlab2")));

        assert_ne!(ptr1, ptr2);
    }

    #[test]
    fn test_tlab_read_object() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from("test_value")));

        unsafe {
            let obj = tlab.get_object(ptr);
            match obj {
                Object::String(s) => assert_eq!(s.as_str(), "test_value"),
                _ => panic!("Expected String object"),
            }
        }
    }

    #[test]
    fn test_alloc_string() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let ptr = tlab.alloc_string("hello world");

        unsafe {
            match ptr.get() {
                Object::String(s) => assert_eq!(s.as_str(), "hello world"),
                _ => panic!("Expected String"),
            }
        }
    }

    #[test]
    fn test_alloc_array() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let values = vec![Value::int(1), Value::int(2), Value::int(3)];
        let ptr = tlab.alloc_array(bex_vm_types::RealizedTy::int(), values);

        unsafe {
            match ptr.get() {
                Object::Array(arr) => {
                    assert_eq!(arr.len(), 3);
                    assert_eq!(arr.get(0), Some(Value::int(1)));
                }
                _ => panic!("Expected Array"),
            }
        }
    }

    #[test]
    fn test_alloc_map() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let mut map = IndexMap::new();
        map.insert(bex_str::BexStr::from("key"), Value::int(42));
        let ptr = tlab.alloc_map(
            bex_vm_types::RealizedTy::string(),
            bex_vm_types::RealizedTy::int(),
            map,
        );

        unsafe {
            match ptr.get() {
                Object::Map(m) => {
                    let entries = m.snapshot_entries();
                    assert_eq!(entries.len(), 1);
                    assert_eq!(entries[0].1, Value::int(42));
                    assert!(
                        matches!(entries[0].0.as_object_ptr().unwrap().get(), Object::String(key) if key == "key")
                    );
                }
                _ => panic!("Expected Map"),
            }
        }
    }

    #[test]
    fn test_alloc_instance() {
        use bex_vm_types::types::Class;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(
                Vec::new(),
                baml_type::Name::new("TestClass"),
            ),
            body: bex_vm_types::ClassBody::Fields(vec![
                bex_vm_types::ClassField {
                    name: "x".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    runtime_type: None,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
                bex_vm_types::ClassField {
                    name: "y".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    runtime_type: None,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(100),
            cleanup: None,
            methods: IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));

        let fields = vec![Value::int(10), Value::int(20)];
        let instance_ptr = tlab.alloc_instance(class_ptr, fields);

        let inst = unsafe { InstanceRef::of(instance_ptr) }.expect("an instance");
        assert_eq!(inst.class(), class_ptr);
        assert_eq!(inst.field_len(), 2);
        assert_eq!(inst.load_value(0), Value::int(10));
    }

    #[test]
    fn test_alloc_variant() {
        use bex_vm_types::types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);

        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Color")),
            variants: vec![
                bex_vm_types::EnumVariant {
                    name: "Red".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                },
                bex_vm_types::EnumVariant {
                    name: "Green".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                },
                bex_vm_types::EnumVariant {
                    name: "Blue".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: Default::default(),
                    skip: false,
                    json_rename: None,
                },
            ],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));

        let variant_ptr = tlab.alloc_variant(enum_ptr, 1);

        unsafe {
            match variant_ptr.get() {
                Object::Variant(v) => {
                    assert_eq!(v.enm, enum_ptr);
                    assert_eq!(v.index, 1);
                }
                _ => panic!("Expected Variant"),
            }
        }
    }

    #[test]
    fn test_miri_tlab_invalidation_and_refill() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("before_gc_1".to_string());
        let obj2 = tlab.alloc_string("before_gc_2".to_string());

        assert!(tlab.is_valid());

        let (stats, _remapped, _forwarding) = unsafe { heap.collect_garbage(&[obj1, obj2]) };
        assert_eq!(stats.live_count, 2);

        tlab.invalidate();

        assert!(!tlab.is_valid());
        assert_eq!(tlab.remaining(), 0);

        let obj3 = tlab.alloc_string("after_gc_1".to_string());
        let obj4 = tlab.alloc_string("after_gc_2".to_string());

        assert!(tlab.is_valid());

        unsafe {
            match obj3.get() {
                Object::String(s) => assert_eq!(s, "after_gc_1"),
                _ => panic!("Expected String"),
            }
            match obj4.get() {
                Object::String(s) => assert_eq!(s, "after_gc_2"),
                _ => panic!("Expected String"),
            }
        }
    }

    #[test]
    fn publish_lands_at_the_reserved_address() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap);
        let reservation = tlab.reserve();
        let ptr = reservation.ptr();
        let reserved = tlab.alloc_debt().balance();
        let published = unsafe {
            tlab.publish(
                reservation,
                Object::String(bex_str::BexStr::from("x".repeat(100))),
            )
        };
        assert_eq!(published, ptr);
        assert!(tlab.alloc_debt().balance() > reserved);
        let Object::String(text) = (unsafe { ptr.get() }) else {
            panic!("expected the published string")
        };
        assert_eq!(text.len(), 100);
    }

    #[test]
    fn an_unpublished_reservation_is_reclaimed() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let live = tlab.alloc_string("live".to_string());
        drop(tlab.reserve());
        let (stats, _, _) = unsafe { heap.collect_garbage(&[live]) };
        assert_eq!(stats.live_count, 1);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "the collector reached a tombstone")]
    fn collecting_a_reachable_reservation_panics() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let reservation = tlab.reserve();
        let _ = unsafe { heap.collect_garbage(&[reservation.ptr()]) };
    }

    #[test]
    fn test_miri_concurrent_tlab_allocation() {
        use std::thread;

        let heap = BexHeap::new(vec![]);

        let handles: Vec<_> = (0..4)
            .map(|thread_id| {
                let heap = Arc::clone(&heap);
                thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);

                    let mut pointers = Vec::new();
                    for i in 0..10 {
                        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!(
                            "thread_{thread_id}_obj_{i}"
                        ))));
                        pointers.push(ptr);
                    }

                    for (i, ptr) in pointers.iter().enumerate() {
                        unsafe {
                            match tlab.get_object(*ptr) {
                                Object::String(s) => {
                                    assert_eq!(s, &format!("thread_{thread_id}_obj_{i}"));
                                }
                                _ => panic!("Expected String"),
                            }
                        }
                    }

                    pointers
                })
            })
            .collect();

        let all_pointers: Vec<Vec<HeapPtr>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();

        let mut seen = std::collections::HashSet::new();
        for thread_pointers in &all_pointers {
            for ptr in thread_pointers {
                assert!(
                    seen.insert(ptr.as_ptr() as usize),
                    "Duplicate pointer {:?} allocated by multiple threads",
                    ptr.as_ptr()
                );
            }
        }

        for (thread_id, thread_pointers) in all_pointers.iter().enumerate() {
            for (i, ptr) in thread_pointers.iter().enumerate() {
                unsafe {
                    match heap.get_object(*ptr) {
                        Object::String(s) => {
                            assert_eq!(s, &format!("thread_{thread_id}_obj_{i}"));
                        }
                        _ => panic!("Expected String"),
                    }
                }
            }
        }
    }

    #[test]
    fn test_miri_concurrent_tlab_refill() {
        use std::thread;

        let heap = BexHeap::new(vec![]);

        let handles: Vec<_> = (0..3)
            .map(|thread_id| {
                let heap = Arc::clone(&heap);
                thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);

                    let mut pointers = Vec::new();
                    for i in 0..100 {
                        let ptr = tlab.alloc(Object::String(bex_str::BexStr::from(format!(
                            "t{thread_id}_o{i}"
                        ))));
                        pointers.push(ptr);
                    }

                    pointers
                })
            })
            .collect();

        let all_pointers: Vec<Vec<HeapPtr>> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();

        let mut seen = std::collections::HashSet::new();
        for thread_pointers in &all_pointers {
            for ptr in thread_pointers {
                assert!(
                    seen.insert(*ptr),
                    "Duplicate pointer from concurrent refill"
                );
            }
        }

        assert_eq!(seen.len(), 300);
    }
    #[test]
    fn concurrent_allocation_while_gen0_grows_across_directory_slots() {
        const THREADS: usize = 4;
        const PER_THREAD: usize = if cfg!(miri) { 3_100 } else { 6_000 };
        let heap = BexHeap::new(vec![]);
        let threads: Vec<_> = (0..THREADS)
            .map(|thread| {
                let heap = Arc::clone(&heap);
                std::thread::spawn(move || {
                    let mut tlab = Tlab::new(heap);
                    (0..PER_THREAD)
                        .map(|i| {
                            let key = u32::try_from(thread * PER_THREAD + i).unwrap();
                            (key, tlab.alloc_string(key.to_string()))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let allocated: Vec<(u32, HeapPtr)> = threads
            .into_iter()
            .flat_map(|thread| thread.join().expect("an allocating thread panicked"))
            .collect();

        let gen0 = unsafe { &*heap.gen0.get() };
        assert!(
            gen0.chunk_count() >= 2,
            "gen0 should span several chunks, has {}",
            gen0.chunk_count()
        );
        for (key, ptr) in allocated {
            assert!(gen0.contains(ptr.cell_start()));
            match unsafe { ptr.get() } {
                Object::String(value) => assert_eq!(value.as_str(), key.to_string()),
                other => panic!("slot for {key} holds {other:?}"),
            }
        }
    }
}

use std::{
    cell::UnsafeCell,
    collections::HashMap,
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use ::bex_vm_types::{Value, errors::StackFrame, types::FutureId};
use bex_external_types::{Handle, WeakHeapRef};
use bex_vm_types::{HeapPtr, InstanceRef, Object};

use crate::{HeapDebuggerConfig, HeapDebuggerState, cell_space::CellSpace, gc_policy::GcSettings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Generation {
    CompileTime,
    Gen0,
    Gen2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnhandledSpawnError {
    pub future_id: FutureId,
    pub value: Value,
    pub trace: Vec<StackFrame>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HeapStats {
    pub compile_time_objects: usize,
    pub active_handles: usize,
    pub tlab_chunks: usize,
    pub runtime_words: usize,
}

#[derive(Default)]
pub(crate) struct FinalizableInstances {
    pub(crate) instances: Vec<HeapPtr>,
    pub(crate) stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finalizable {
    Neither,
    Class,
}

impl Finalizable {
    pub fn of(object: &Object) -> Self {
        match object {
            Object::Class(class) if class.cleanup.is_some() => Self::Class,
            _ => Self::Neither,
        }
    }
}

pub struct BexHeap {
    compile_time: Vec<Object>,
    pub(crate) functions: btel_types::FunctionLookup<HeapPtr>,
    pub(crate) span_definitions: std::sync::Mutex<HashMap<String, btel_types::FunctionId>>,

    pub(crate) gen0: UnsafeCell<CellSpace>,

    pub(crate) gen2: UnsafeCell<CellSpace>,

    pub(crate) inactive: UnsafeCell<CellSpace>,

    gen0_blocks: AtomicUsize,

    pub(crate) handles: RwLock<HashMap<usize, HeapPtr>>,
    pub(crate) hotswap: crate::hotswap::HotswapTable,
    pub(crate) hotswap_on: std::sync::atomic::AtomicBool,

    handles_by_ptr: RwLock<HashMap<HeapPtr, (usize, Weak<bex_external_types::HandleInner>)>>,

    next_handle_key: AtomicUsize,

    pending_finalizers: Mutex<Vec<(HeapPtr, HeapPtr)>>,

    pending_unhandled_spawn_errors: Mutex<Vec<UnhandledSpawnError>>,

    pub(crate) has_finalizable_classes: AtomicBool,

    pub(crate) finalizable: Mutex<FinalizableInstances>,

    pub(crate) gc_policy: crate::gc_policy::AllocationBudget,
    root_release_epoch: AtomicUsize,
    gc_activity: Arc<tokio::sync::Notify>,

    pub(crate) growth_lock: Mutex<()>,

    #[cfg(feature = "gc_profiling")]
    allocs_since_gc: AtomicUsize,

    debug_state: HeapDebuggerState,
}

unsafe impl Send for BexHeap {}
unsafe impl Sync for BexHeap {}

impl Drop for BexHeap {
    fn drop(&mut self) {
        unsafe {
            self.drop_uncopied(&[&*self.gen0.get(), &*self.gen2.get(), &*self.inactive.get()]);
        }
    }
}

impl bex_vm_types::Survival for BexHeap {
    fn survived(&self, ptr: HeapPtr) -> bool {
        match self.generation_of(ptr) {
            Generation::CompileTime | Generation::Gen2 => true,
            Generation::Gen0 => false,
        }
    }
}

impl WeakHeapRef for BexHeap {
    fn release_handle(&self, handle_key: usize) {
        let mut handles = self.handles.write().expect("handles lock poisoned");
        let Some(ptr) = handles.remove(&handle_key) else {
            return;
        };
        let mut by_ptr = self.handles_by_ptr.write().expect("handles lock poisoned");
        if by_ptr.get(&ptr).is_some_and(|(key, _)| *key == handle_key) {
            by_ptr.remove(&ptr);
        }
        drop(by_ptr);
        drop(handles);
        self.notify_root_released();
    }

    fn resolve_handle_ptr(&self, slab_key: usize) -> Option<HeapPtr> {
        let handles = self.handles.read().expect("handles lock poisoned");
        handles.get(&slab_key).copied()
    }
}

impl BexHeap {
    pub fn new(compile_time_objects: Vec<Object>) -> Arc<Self> {
        Self::build_unsealed_default(compile_time_objects).seal()
    }

    pub fn with_debug(compile_time_objects: Vec<Object>, debug: HeapDebuggerConfig) -> Arc<Self> {
        Self::build_unsealed(compile_time_objects, debug).seal()
    }

    pub fn build_unsealed(compile_time_objects: Vec<Object>, debug: HeapDebuggerConfig) -> Self {
        Self::build_unsealed_with_gc(compile_time_objects, debug, GcSettings::default())
    }

    pub fn build_unsealed_with_gc(
        mut compile_time_objects: Vec<Object>,
        debug: HeapDebuggerConfig,
        gc: GcSettings,
    ) -> Self {
        Self::add_shared_variants(&mut compile_time_objects);

        Self::resolve_function_constants(&mut compile_time_objects);

        let has_finalizable_classes = compile_time_objects
            .iter()
            .any(|o| matches!(o, Object::Class(c) if c.cleanup.is_some()));

        Self {
            compile_time: compile_time_objects,
            functions: btel_types::FunctionLookup::default(),
            span_definitions: std::sync::Mutex::default(),
            gen0: UnsafeCell::default(),
            gen2: UnsafeCell::default(),
            inactive: UnsafeCell::default(),
            gen0_blocks: AtomicUsize::new(0),
            handles: RwLock::new(HashMap::new()),
            hotswap: crate::hotswap::HotswapTable::default(),
            hotswap_on: std::sync::atomic::AtomicBool::new(false),
            handles_by_ptr: RwLock::new(HashMap::new()),
            next_handle_key: AtomicUsize::new(0),
            pending_finalizers: Mutex::new(Vec::new()),
            pending_unhandled_spawn_errors: Mutex::new(Vec::new()),
            has_finalizable_classes: AtomicBool::new(has_finalizable_classes),
            finalizable: Mutex::new(FinalizableInstances::default()),
            gc_policy: crate::gc_policy::AllocationBudget::new(gc),
            root_release_epoch: AtomicUsize::new(0),
            gc_activity: Arc::new(tokio::sync::Notify::new()),
            growth_lock: Mutex::new(()),
            #[cfg(feature = "gc_profiling")]
            allocs_since_gc: AtomicUsize::new(0),
            debug_state: HeapDebuggerState::new(debug),
        }
    }

    pub fn build_unsealed_default(compile_time_objects: Vec<Object>) -> Self {
        Self::build_unsealed(compile_time_objects, HeapDebuggerConfig::from_env())
    }

    pub fn build_unsealed_default_with_gc(
        compile_time_objects: Vec<Object>,
        gc: GcSettings,
    ) -> Self {
        Self::build_unsealed_with_gc(compile_time_objects, HeapDebuggerConfig::from_env(), gc)
    }

    pub fn seal(mut self) -> Arc<Self> {
        #[cfg(debug_assertions)]
        self.assert_compile_time_closed();
        for index in 0..self.compile_time.len() {
            let ptr = self.compile_time_ptr(index);
            if let Object::Function(function) = &mut self.compile_time[index] {
                function.telemetry_function_id = Some(
                    self.functions
                        .register_static(ptr, &function.telemetry_registration)
                        .expect("compile-time functions exceed the FunctionId space"),
                );
            }
        }
        Arc::new(self)
    }

    #[cfg(debug_assertions)]
    fn assert_compile_time_closed(&mut self) {
        let (start, len) = (self.compile_time.as_ptr(), self.compile_time.len());
        let is_compile_time = |ptr: &HeapPtr| {
            let end = unsafe { start.add(len) };
            (start..end).contains(&ptr.as_ptr().cast_const())
        };
        for (index, object) in self.compile_time.iter_mut().enumerate() {
            crate::gc::visit_refs(object, &mut |ptr| {
                assert!(
                    ptr.is_null() || is_compile_time(ptr),
                    "compile-time object {index} references runtime {ptr:?}"
                );
            });
        }
    }

    pub fn set_compile_time_object(&mut self, index: usize, object: Object) {
        self.compile_time[index] = object;
    }

    pub fn compile_time_object_mut(&mut self, index: usize) -> &mut Object {
        &mut self.compile_time[index]
    }

    fn add_shared_variants(objects: &mut Vec<Object>) {
        let enums: Vec<(usize, usize)> = objects
            .iter()
            .enumerate()
            .filter_map(|(index, object)| match object {
                Object::Enum(enm) => Some((index, enm.variants.len())),
                _ => None,
            })
            .collect();
        let total: usize = enums.iter().map(|&(_, count)| count).sum();
        if total == 0 {
            return;
        }
        let first = objects.len();
        objects.reserve_exact(total);
        for &(_, count) in &enums {
            objects.extend((0..count).map(|index| {
                Object::Variant(bex_vm_types::types::Variant {
                    enm: HeapPtr::null(),
                    index,
                })
            }));
        }

        let base = objects.as_mut_ptr();
        let ptr_at = |index: usize| -> HeapPtr {
            let ptr = unsafe { base.add(index) };
            #[cfg(feature = "heap_debug")]
            unsafe {
                HeapPtr::from_ptr(ptr, 0)
            }
            #[cfg(not(feature = "heap_debug"))]
            unsafe {
                HeapPtr::from_ptr(ptr)
            }
        };
        let mut next = first;
        for (enum_index, count) in enums {
            let enm = ptr_at(enum_index);
            for object in &mut objects[next..next + count] {
                if let Object::Variant(variant) = object {
                    variant.enm = enm;
                }
            }
            if let Object::Enum(declaration) = &mut objects[enum_index] {
                declaration.shared_variants = (next..next + count).map(ptr_at).collect();
            }
            next += count;
        }
    }

    fn resolve_function_constants(objects: &mut [Object]) {
        let base_ptr = objects.as_ptr();

        let resolve_idx = |idx: bex_vm_types::ObjectIndex| -> bex_vm_types::HeapPtr {
            let ptr = unsafe { base_ptr.add(idx.into_raw()) as *mut Object };
            #[cfg(feature = "heap_debug")]
            unsafe {
                bex_vm_types::HeapPtr::from_ptr(ptr, 0)
            }
            #[cfg(not(feature = "heap_debug"))]
            unsafe {
                bex_vm_types::HeapPtr::from_ptr(ptr)
            }
        };

        for obj in objects.iter_mut() {
            if let Object::Function(func) = obj {
                func.bytecode.resolved_constants = func
                    .bytecode
                    .constants
                    .iter()
                    .map(|cv| match cv {
                        bex_vm_types::ConstValue::Type(_) => bex_vm_types::Value::NULL,
                        bex_vm_types::ConstValue::ClassWithTypeArgs { .. }
                        | bex_vm_types::ConstValue::Literal(_) => bex_vm_types::Value::NULL,
                        other => other.to_value(resolve_idx),
                    })
                    .collect();
            } else if let Object::Interface(interface) = obj {
                if let Some(default) = &mut interface.structural_default {
                    default.method_ptrs = default
                        .methods
                        .iter()
                        .map(|(m, idx)| (m.clone(), resolve_idx(*idx)))
                        .collect();
                }
                for method in &mut interface.methods {
                    if let Some(default) = method.default {
                        method.default_fn = resolve_idx(default);
                    }
                }
            } else if let Object::Class(class) = obj {
                for method in class.methods.values_mut() {
                    method.function_ptr = resolve_idx(method.function);
                }
                if let Some(cleanup) = &mut class.cleanup {
                    cleanup.function_ptr = resolve_idx(cleanup.function);
                }
            }
        }
    }

    pub fn bind_type_heads(&mut self) {
        let tags: Vec<Option<baml_type::typetag::TypeTag>> = self
            .compile_time
            .iter()
            .map(Self::declaration_tag)
            .collect();
        let ptrs: Vec<HeapPtr> = (0..self.compile_time.len())
            .map(|index| self.compile_time_ptr(index))
            .collect();
        for object in &mut self.compile_time {
            bex_vm_types::head_walk::visit_object_heads_mut(object, &mut |head| {
                if head.is_resolved() {
                    return;
                }
                let tag = head.tag();
                if let Some(index) = tag.static_index()
                    && tags.get(index).copied().flatten() == Some(tag)
                {
                    head.resolve(ptrs[index]);
                }
            });
        }
        let mut unbound: Vec<String> = Vec::new();
        for object in &self.compile_time {
            bex_vm_types::head_walk::visit_object_heads(object, &mut |head| {
                if head.is_resolved() {
                    return;
                }
                let context = match object {
                    Object::Class(class) => format!("class {}", class.name()),
                    Object::Enum(enm) => format!("enum {}", enm.name()),
                    Object::Interface(interface) => format!("interface {}", interface.name()),
                    Object::TypeAlias(alias) => format!("type alias {}", alias.name()),
                    Object::Function(function) => format!("function {}", function.name()),
                    Object::ImplRule(rule) => format!("impl rule at {:?}", rule.interface_head),
                    other => format!("{:?} object", bex_vm_types::ObjectType::of(other)),
                };
                unbound.push(format!(
                    "  {context}: head {:?} (tag {:?})",
                    head.declared_name(),
                    head.tag(),
                ));
            });
        }
        assert!(
            unbound.is_empty(),
            "compile-time image contains heads nothing declares:\n{}",
            unbound.join("\n"),
        );
    }

    pub fn assert_switch_tables_dispatch(&self) {
        let undispatchable: Vec<String> = self
            .compile_time
            .iter()
            .filter_map(|object| match object {
                Object::Function(function) => Some(function),
                _ => None,
            })
            .flat_map(|function| {
                function
                    .bytecode
                    .switch_tables
                    .iter()
                    .enumerate()
                    .filter(|(_, table)| !table.dispatch.is_dispatchable())
                    .map(|(index, table)| {
                        format!(
                            "  function {}: switch table {index} over [{}]",
                            function.name(),
                            table.key_names.join(", ")
                        )
                    })
            })
            .collect();
        assert!(
            undispatchable.is_empty(),
            "compile-time image contains switch tables that cannot dispatch:\n{}",
            undispatchable.join("\n"),
        );
    }

    pub fn declaration_tag(object: &Object) -> Option<baml_type::typetag::TypeTag> {
        object.declaration_tag()
    }

    pub fn compile_time_len(&self) -> usize {
        self.compile_time.len()
    }

    pub(crate) fn compile_time_object(&self, index: usize) -> &Object {
        &self.compile_time[index]
    }

    pub fn compile_time_boundary(&self) -> usize {
        self.compile_time.len()
    }

    #[inline]
    pub fn is_compile_time_ptr(&self, ptr: HeapPtr) -> bool {
        if self.compile_time.is_empty() {
            return false;
        }
        let raw_ptr = ptr.as_ptr() as *const Object;
        let start = self.compile_time.as_ptr();
        let end = unsafe { start.add(self.compile_time.len()) };
        raw_ptr >= start && raw_ptr < end
    }

    #[allow(
        clippy::inline_always,
        reason = "names a class on every compiled field access"
    )]
    #[inline(always)]
    pub fn compile_time_ptr(&self, index: usize) -> HeapPtr {
        assert!(
            index < self.compile_time.len(),
            "compile-time index {index} out of bounds (len={})",
            self.compile_time.len()
        );
        let raw_ptr = &self.compile_time[index] as *const Object as *mut Object;
        unsafe { self.make_heap_ptr(raw_ptr) }
    }

    #[inline]
    pub fn generation_of(&self, ptr: HeapPtr) -> Generation {
        if self.is_compile_time_ptr(ptr) {
            return Generation::CompileTime;
        }
        if unsafe { (*self.gen2.get()).contains(ptr.cell_start()) } {
            Generation::Gen2
        } else {
            Generation::Gen0
        }
    }

    pub fn root_release_epoch(&self) -> usize {
        self.root_release_epoch.load(Ordering::Acquire)
    }

    pub fn notify_root_released(&self) {
        self.root_release_epoch.fetch_add(1, Ordering::Release);
        self.gc_activity.notify_one();
    }

    pub fn gc_activity(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.gc_activity)
    }

    pub(crate) fn alloc_cell_block(&self, words: usize, payload: isize) -> (*mut AtomicU64, bool) {
        let bytes = isize::try_from(words * size_of::<u64>()).unwrap_or(isize::MAX);
        let crossed = self.gc_policy.adjust(bytes.saturating_add(payload));
        let _guard = self.growth_lock.lock().unwrap();
        let block = unsafe { (*self.gen0.get()).carve(words) };
        self.gen0_blocks.fetch_add(1, Ordering::Relaxed);
        (block, crossed)
    }

    pub unsafe fn get_object(&self, idx: HeapPtr) -> &Object {
        #[cfg(feature = "heap_debug")]
        self.debug_assert_valid_index(idx);

        let obj = unsafe { idx.get() };

        self.debug_assert_not_sentinel(obj);
        obj
    }

    pub fn stats(&self) -> HeapStats {
        let runtime_words = {
            let _guard = self.growth_lock.lock().unwrap();
            unsafe { (*self.gen0.get()).used_words() + (*self.gen2.get()).used_words() }
        };
        HeapStats {
            compile_time_objects: self.compile_time.len(),
            active_handles: self.handles.read().expect("handles lock poisoned").len(),
            tlab_chunks: self.gen0_blocks.load(Ordering::Relaxed),
            runtime_words,
        }
    }

    pub fn should_gc(&self) -> bool {
        self.gc_policy.due()
    }

    #[cfg(feature = "gc_profiling")]
    pub(crate) fn reset_gc_counter(&self) {
        self.allocs_since_gc.store(0, Ordering::Relaxed);
    }

    #[cfg(feature = "gc_profiling")]
    pub(crate) fn record_alloc(&self) {
        self.allocs_since_gc.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(feature = "gc_profiling")]
    pub(crate) fn allocs_since_gc(&self) -> usize {
        self.allocs_since_gc.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn cell_counts(&self) -> [usize; 2] {
        let spaces = unsafe { [&*self.gen0.get(), &*self.gen2.get()] };
        spaces.map(|space| {
            let mut cells = 0;
            space.for_each_cell(|cell| {
                cells += 1;
                unsafe { self.cell_words(cell) }
            });
            cells
        })
    }

    #[cfg(test)]
    pub(crate) fn gen2_objects(&self) -> Vec<*mut Object> {
        let mut objects = Vec::new();
        unsafe { &*self.gen2.get() }.for_each_cell(|cell| {
            if let crate::cell_space::CellBody::Object(object) =
                unsafe { crate::cell_space::CellBody::at(cell) }
            {
                objects.push(object);
            }
            unsafe { self.cell_words(cell) }
        });
        objects
    }

    pub(crate) fn reset_gen0_blocks(&self) {
        self.gen0_blocks.store(0, Ordering::Relaxed);
    }

    pub(crate) fn debug_state(&self) -> &HeapDebuggerState {
        &self.debug_state
    }

    pub(crate) fn update_handles(&self, forwarding: &crate::gc::Forwarding<'_>) {
        {
            let handles = self.handles.read().expect("handles lock poisoned");
            for (&key, ptr) in handles.iter() {
                assert!(
                    forwarding.get(*ptr).is_some(),
                    "handle {key} with ptr {ptr:?} was not kept by the collection — \
                     handles must be passed as GC roots via `collect_handle_roots`"
                );
            }
        }
        let moved = |ptr: HeapPtr| forwarding.get(ptr).expect("a handle's object was kept");
        let mut handles = self.handles.write().expect("handles lock poisoned");
        for ptr in handles.values_mut() {
            *ptr = moved(*ptr);
        }
        let mut by_ptr = self.handles_by_ptr.write().expect("handles lock poisoned");
        *by_ptr = std::mem::take(&mut *by_ptr)
            .into_iter()
            .map(|(ptr, entry)| (moved(ptr), entry))
            .collect();
    }

    pub fn note_finalizable_class(&self) {
        self.has_finalizable_classes.store(true, Ordering::Release);
    }

    #[inline]
    pub unsafe fn needs_finalizer_registration(object: &Object) -> bool {
        let Object::RustInstance(instance) = object else {
            return false;
        };
        matches!(unsafe { instance.class.get() }, Object::Class(class) if class.cleanup.is_some())
    }

    pub(crate) fn needs_finalizer(instance: InstanceRef) -> bool {
        instance.class_object().cleanup.is_some()
    }

    pub fn note_rewrite(&self, before: Finalizable, after: Finalizable) {
        if before != after && after == Finalizable::Class {
            self.invalidate_finalizable_instances();
        }
    }

    pub fn register_finalizable(&self, instance: HeapPtr) {
        self.finalizable
            .lock()
            .expect("finalizable lock poisoned")
            .instances
            .push(instance);
    }

    pub fn invalidate_finalizable_instances(&self) {
        self.has_finalizable_classes.store(true, Ordering::Release);
        self.finalizable
            .lock()
            .expect("finalizable lock poisoned")
            .stale = true;
    }

    pub(crate) fn push_pending_finalizer(&self, instance: HeapPtr, cleanup: HeapPtr) {
        self.pending_finalizers
            .lock()
            .expect("pending_finalizers lock poisoned")
            .push((instance, cleanup));
    }

    pub fn take_pending_finalizers(&self) -> Vec<(HeapPtr, HeapPtr)> {
        std::mem::take(
            &mut *self
                .pending_finalizers
                .lock()
                .expect("pending_finalizers lock poisoned"),
        )
    }

    pub(crate) fn push_unhandled_spawn_error(&self, error: UnhandledSpawnError) {
        self.pending_unhandled_spawn_errors
            .lock()
            .expect("pending_unhandled_spawn_errors lock poisoned")
            .push(error);
    }

    pub fn take_unhandled_spawn_errors(&self) -> Vec<UnhandledSpawnError> {
        std::mem::take(
            &mut *self
                .pending_unhandled_spawn_errors
                .lock()
                .expect("pending_unhandled_spawn_errors lock poisoned"),
        )
    }

    pub fn create_handle(self: &Arc<Self>, ptr: HeapPtr) -> Handle {
        let mut handles = self.handles.write().expect("handles lock poisoned");
        let mut by_ptr = self.handles_by_ptr.write().expect("handles lock poisoned");
        if let Some((_, weak)) = by_ptr.get(&ptr)
            && let Some(inner) = weak.upgrade()
        {
            return Handle::from_inner(inner);
        }

        let handle_key = self.next_handle_key.fetch_add(1, Ordering::Relaxed);
        handles.insert(handle_key, ptr);
        let handle = Handle::new(handle_key, Arc::clone(self) as Arc<dyn WeakHeapRef>);
        by_ptr.insert(ptr, (handle_key, handle.downgrade_inner()));
        handle
    }

    #[must_use]
    pub fn owns_handle(self: &Arc<Self>, handle: &Handle) -> bool {
        handle.is_of_heap(&(Arc::clone(self) as Arc<dyn WeakHeapRef>))
    }

    pub fn collect_handle_roots(&self) -> Vec<HeapPtr> {
        self.handles
            .read()
            .expect("handles lock poisoned")
            .values()
            .copied()
            .collect()
    }
}

impl std::fmt::Debug for BexHeap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BexHeap")
            .field("compile_time_len", &self.compile_time.len())
            .field("gen0_blocks", &self.gen0_blocks.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    const fn assert_sync<T: Sync>() {}

    assert_send::<BexHeap>();
    assert_sync::<BexHeap>();
};

#[cfg(test)]
mod tests {
    use super::*;

    fn function_switching_through(table: bex_vm_types::bytecode::SwitchTable) -> Object {
        use bex_vm_types::{
            Bytecode, Function, FunctionKind, bytecode::Instruction, types::FunctionOrigin,
        };
        Object::Function(Box::new(Function {
            identity: bex_vm_types::types::FunctionIdentity::Declared(
                bex_vm_types::types::FnPath::Free(bex_vm_types::types::LocalName::new(
                    Vec::new(),
                    baml_base::Name::new("pick"),
                )),
            ),
            source_file: "user.baml".to_string(),
            docstring: None,
            arity: 0,
            real_local_count: 0,
            bytecode: Bytecode {
                instructions: vec![Instruction::DenseTag(0), Instruction::Return],
                switch_tables: vec![table],
                ..Bytecode::default()
            },
            kind: FunctionKind::Bytecode,
            telemetry_function_id: None,
            telemetry_registration: bex_vm_types::FunctionRegistration::default(),
            telemetry_policy_id: bex_vm_types::TelemetryPolicyId::none(),
            hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
            local_names: Vec::new(),
            debug_locals: Vec::new(),
            span: baml_type::Span::fake(),
            return_type: bex_vm_types::TyTemplate::Unknown,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: String::new(),
            throws_type: bex_vm_types::TyTemplate::Never,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: HeapPtr::null(),
        }))
    }

    fn keys_of(values: &[i64]) -> Vec<bex_vm_types::bytecode::SwitchKey> {
        values
            .iter()
            .copied()
            .map(bex_vm_types::bytecode::SwitchKey::Kind)
            .collect()
    }

    #[test]
    fn an_image_whose_switches_are_solved_loads() {
        use bex_vm_types::bytecode::{SwitchDispatch, SwitchTable};
        let keys = keys_of(&[1, 100, 5_000, 70_000]);
        let heap = BexHeap::build_unsealed_default(vec![function_switching_through(SwitchTable {
            dispatch: SwitchDispatch::solved(&keys, |_| {
                unreachable!("a switch of kind keys names no declaration")
            }),
            key_names: vec!["one".to_string()],
        })]);
        heap.assert_switch_tables_dispatch();
    }

    #[test]
    #[should_panic(expected = "function pick: switch table 0 over [one, hundred]")]
    fn an_image_with_an_unsolved_switch_is_refused() {
        use bex_vm_types::bytecode::SwitchTable;
        let heap = BexHeap::build_unsealed_default(vec![function_switching_through(
            SwitchTable::of_keys(
                keys_of(&[1, 100]),
                vec!["one".to_string(), "hundred".to_string()],
            ),
        )]);
        heap.assert_switch_tables_dispatch();
    }

    #[test]
    fn handles_to_one_object_share_a_key() {
        let heap = BexHeap::new(vec![Object::String("shared".into())]);
        let ptr = heap.compile_time_ptr(0);

        let first = heap.create_handle(ptr);
        let second = heap.create_handle(ptr);
        assert_eq!(first, second, "one object must yield one handle identity");
        assert_eq!(
            heap.handles.read().unwrap().len(),
            1,
            "a shared handle occupies one slot, not one per request"
        );
    }

    #[test]
    fn a_shared_handle_releases_once_every_holder_drops() {
        let heap = BexHeap::new(vec![Object::String("shared".into())]);
        let ptr = heap.compile_time_ptr(0);

        let first = heap.create_handle(ptr);
        let second = heap.create_handle(ptr);
        let key = first.slab_key();

        drop(first);
        assert_eq!(
            heap.resolve_handle_ptr(key),
            Some(ptr),
            "the object is still held by `second`"
        );

        drop(second);
        assert_eq!(
            heap.resolve_handle_ptr(key),
            None,
            "the last holder releases the object"
        );
        assert!(heap.handles_by_ptr.read().unwrap().is_empty());
    }

    #[test]
    fn a_released_object_mints_a_new_handle() {
        let heap = BexHeap::new(vec![Object::String("shared".into())]);
        let ptr = heap.compile_time_ptr(0);

        let first = heap.create_handle(ptr);
        let first_key = first.slab_key();
        drop(first);

        let second = heap.create_handle(ptr);
        assert_ne!(
            second.slab_key(),
            first_key,
            "a fresh handle must not reuse a released key"
        );
        assert_eq!(heap.resolve_handle_ptr(second.slab_key()), Some(ptr));
    }

    #[test]
    fn test_new_heap_with_objects() {
        let objects: Vec<Object> = vec![
            Object::String("hello".into()),
            Object::String("world".into()),
        ];
        let heap = BexHeap::new(objects);
        assert_eq!(heap.compile_time_boundary(), 2);
    }

    #[test]
    fn test_heap_stats() {
        let compile_time: Vec<Object> = vec![Object::String("builtin".into())];
        let heap = BexHeap::new(compile_time);

        let stats = heap.stats();
        assert_eq!(stats.compile_time_objects, 1);
        assert_eq!(stats.tlab_chunks, 0);

        let _block = heap.alloc_cell_block(64, 0);
        assert_eq!(heap.stats().tlab_chunks, 1);
    }

}

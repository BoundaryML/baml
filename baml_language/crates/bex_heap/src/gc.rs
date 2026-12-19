use std::sync::atomic::AtomicU64;

use bex_vm_types::{
    ClassLayout, CleanupSubject, FutureRead, HeapPtr, InstanceRef, Meter, OBJECT_CELL_WORDS,
    Object, RustPayload, Value,
    types::{Future, Objects, Slots},
};

use crate::{
    BexHeap,
    cell_space::{CellBody, CellSpace, Cursor, forward_to, forwarding_address, is_forwarded},
};

#[derive(Debug, Clone)]
pub struct GcStats {
    pub live_count: usize,
    pub collected_count: usize,
    pub live_payload_bytes: usize,
    pub profile: crate::GcProfile,
}

pub struct Forwarding<'heap> {
    heap: &'heap BexHeap,
    #[cfg_attr(
        not(feature = "heap_debug"),
        allow(dead_code, reason = "held so the old spaces outlive root forwarding")
    )]
    from_space: [CellSpace; 2],
}

impl Forwarding<'_> {
    pub fn get(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        self.heap.forwarded(ptr)
    }

    #[cfg(feature = "heap_debug")]
    pub fn in_from_space(&self, ptr: HeapPtr) -> bool {
        self.from_space
            .iter()
            .any(|space| space.contains(ptr.cell_start()))
    }
}

impl bex_vm_types::Forwarding for Forwarding<'_> {
    fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        self.get(ptr)
    }
}

struct Scan {
    cursor: Cursor,
    cells: usize,
    words: usize,
    census: Meter,
}

impl BexHeap {
    pub unsafe fn collect_garbage(
        &self,
        roots: &[HeapPtr],
    ) -> (GcStats, Vec<HeapPtr>, Forwarding<'_>) {
        self.copy_collection(roots)
    }

    pub(crate) fn forwarded(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        if ptr.is_null() || self.is_compile_time_ptr(ptr) {
            return Some(ptr);
        }
        let cell = ptr.cell_start();
        if !unsafe { is_forwarded(cell) } {
            return None;
        }
        let (to, _) = unsafe { forwarding_address(cell) };
        Some(self.ptr_to(to))
    }

    fn ptr_to(&self, cell: *mut AtomicU64) -> HeapPtr {
        unsafe { self.make_heap_ptr(cell.cast()) }
    }

    fn forward(&self, ptr: HeapPtr) -> HeapPtr {
        if let Some(moved) = self.forwarded(ptr) {
            return moved;
        }
        debug_assert!(
            ptr.is_instance() || !matches!(unsafe { ptr.get() }, Object::Tombstone),
            "the collector reached a tombstone at {ptr:?}: a stale pointer, or a \
             reservation dropped or held unpublished across a collection"
        );
        let old = ptr.cell_start();
        let words = if ptr.is_instance() {
            self.instance_words(unsafe { InstanceRef::from_cell(old) })
        } else {
            OBJECT_CELL_WORDS
        };
        let new = unsafe {
            let to = (*self.inactive.get()).carve(words);
            std::ptr::copy_nonoverlapping(old, to, words);
            forward_to(old, to);
            to
        };
        self.ptr_to(new)
    }

    fn scan(&self, scan: &mut Scan) {
        while let Some(cell) = unsafe { (*self.inactive.get()).next_cell(&mut scan.cursor) } {
            let words = match unsafe { CellBody::at(cell) } {
                CellBody::Object(object) => {
                    let object = unsafe { &mut *object };
                    visit_refs(object, &mut |ptr| *ptr = self.forward(*ptr));
                    object.measure(&mut scan.census);
                    OBJECT_CELL_WORDS
                }
                CellBody::Instance(instance) => {
                    visit_instance_refs(instance, &mut |ptr| *ptr = self.forward(*ptr))
                }
            };
            scan.cursor.advance(words);
            scan.cells += 1;
            scan.words += words;
        }
    }

    fn class_declaration(&self, class: HeapPtr) -> &'static bex_vm_types::Class {
        let class = self.forwarded(class).unwrap_or(class);
        match unsafe { class.get() } {
            Object::Class(class) => class,
            other => unreachable!(
                "an instance's class is a {}",
                bex_vm_types::ObjectType::of(other)
            ),
        }
    }

    fn instance_words(&self, instance: InstanceRef) -> usize {
        ClassLayout::of(self.class_declaration(instance.class())).words()
    }

    pub(crate) unsafe fn cell_words(&self, cell: *mut AtomicU64) -> usize {
        let (cell, object) = if unsafe { is_forwarded(cell) } {
            unsafe { forwarding_address(cell) }
        } else {
            let body = unsafe { CellBody::at(cell) };
            (cell, matches!(body, CellBody::Object(_)))
        };
        if object {
            OBJECT_CELL_WORDS
        } else {
            self.instance_words(unsafe { InstanceRef::from_cell(cell) })
        }
    }

    unsafe fn scan_dead_finalizers(&self, gens: &[&CellSpace]) -> Vec<HeapPtr> {
        if !self
            .has_finalizable_classes
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Vec::new();
        }
        let mut finalizable = self.finalizable.lock().expect("finalizable lock poisoned");
        debug_assert!(
            !finalizable.stale,
            "the collection refreshes a stale finalizable list before tracing"
        );
        finalizable.instances.sort_unstable();
        finalizable.instances.dedup();
        let mut seeds = Vec::new();
        for &ptr in &finalizable.instances {
            #[cfg(test)]
            tests::FINALIZER_SCAN_VISITS.with(|visits| visits.set(visits.get() + 1));
            if self.forwarded(ptr).is_some() {
                continue;
            }
            let position = gens
                .iter()
                .enumerate()
                .find_map(|(generation, space)| {
                    Some((generation, space.position(ptr.cell_start())?))
                })
                .unwrap_or_else(|| unreachable!("finalizable entry {ptr:?} is outside from-space"));
            let subject =
                unsafe { CleanupSubject::at(ptr) }.expect("finalizable entries are instances");
            if subject.is_cleaned() {
                continue;
            }
            if self.class_declaration(subject.class()).cleanup().is_some() {
                seeds.push((position, ptr));
            }
        }
        seeds.sort_unstable_by_key(|&(order, _)| order);
        seeds.into_iter().map(|(_, instance)| instance).collect()
    }

    unsafe fn refresh_finalizable_instances(&self) {
        let mut finalizable = self.finalizable.lock().expect("finalizable lock poisoned");
        if !finalizable.stale {
            return;
        }
        finalizable.instances.clear();
        for space in unsafe { [&*self.gen0.get(), &*self.gen2.get()] } {
            space.for_each_cell(|cell| {
                let needs_finalizer = match unsafe { CellBody::at(cell) } {
                    CellBody::Instance(instance) => Self::needs_finalizer(instance),
                    CellBody::Object(object) => unsafe {
                        Self::needs_finalizer_registration(&*object)
                    },
                };
                if needs_finalizer {
                    finalizable.instances.push(self.ptr_to(cell));
                }
                unsafe { self.cell_words(cell) }
            });
        }
        finalizable.stale = false;
    }

    fn update_finalizable_instances(&self) {
        self.finalizable
            .lock()
            .expect("finalizable lock poisoned")
            .instances
            .retain_mut(|ptr| self.forwarded(*ptr).map(|new_ptr| *ptr = new_ptr).is_some());
    }

    unsafe fn keepalive_finalizers(&self, scan: &mut Scan) {
        let seeds = unsafe { self.scan_dead_finalizers(&[&*self.gen0.get(), &*self.gen2.get()]) };
        let instances: Vec<_> = seeds.into_iter().map(|seed| self.forward(seed)).collect();
        self.scan(scan);
        for instance in instances {
            let copy = unsafe { CleanupSubject::at(instance) }.expect("a finalizable instance");
            let cleanup = self
                .class_declaration(copy.class())
                .cleanup()
                .expect("its class has a finalizer");
            self.push_pending_finalizer(instance, cleanup);
        }
    }

    unsafe fn scan_unhandled_spawn_errors(
        &self,
        gens: &[&CellSpace],
    ) -> Vec<crate::UnhandledSpawnError> {
        let mut errors = Vec::new();
        for space in gens {
            space.for_each_cell(|cell| {
                if !unsafe { is_forwarded(cell) }
                    && let CellBody::Object(object) = unsafe { CellBody::at(cell) }
                    && let Object::Future(future) = unsafe { &*object }
                {
                    Self::report_unhandled(future, &mut errors);
                }
                unsafe { self.cell_words(cell) }
            });
        }
        errors
    }

    fn report_unhandled(future: &Future, errors: &mut Vec<crate::UnhandledSpawnError>) {
        if future.is_observed() {
            return;
        }
        if let FutureRead::Error(value) = future.read()
            && future.try_mark_reported()
        {
            errors.push(crate::UnhandledSpawnError {
                future_id: future.id(),
                value,
                trace: future.error_trace(),
                cancelled: future.was_cancelled(),
            });
        }
    }

    unsafe fn keepalive_unhandled_spawn_errors(&self, scan: &mut Scan) {
        let errors =
            unsafe { self.scan_unhandled_spawn_errors(&[&*self.gen0.get(), &*self.gen2.get()]) };
        let errors: Vec<_> = errors
            .into_iter()
            .map(|error| {
                let value = error
                    .value
                    .as_object_ptr()
                    .map_or(error.value, |ptr| Value::object(self.forward(ptr)));
                crate::UnhandledSpawnError { value, ..error }
            })
            .collect();
        self.scan(scan);
        for error in errors {
            self.push_unhandled_spawn_error(error);
        }
    }

    fn copy_collection(&self, roots: &[HeapPtr]) -> (GcStats, Vec<HeapPtr>, Forwarding<'_>) {
        let mut profile = unsafe { crate::gc_profile::GcProfiler::start(self, roots.len()) };

        self.bump_epoch();

        unsafe { self.refresh_finalizable_instances() };

        unsafe { (*self.inactive.get()).clear() };
        let mut scan = Scan {
            cursor: Cursor::default(),
            cells: 0,
            words: 0,
            census: Meter::census(),
        };
        profile.finish_phase(crate::gc_profile::HeapPhase::Prepare);

        let remapped_roots: Vec<HeapPtr> = roots.iter().map(|&root| self.forward(root)).collect();
        self.scan(&mut scan);
        profile.finish_phase(crate::gc_profile::HeapPhase::Trace);

        unsafe {
            self.keepalive_unhandled_spawn_errors(&mut scan);
            self.keepalive_finalizers(&mut scan);
        }
        profile.finish_phase(crate::gc_profile::HeapPhase::Keepalive);

        self.update_function_lookup();
        self.update_finalizable_instances();
        profile.finish_phase(crate::gc_profile::HeapPhase::Fixup);

        let collected_count = unsafe { self.drop_dead_objects() };
        let from_space = {
            let _stats = self.growth_lock.lock().unwrap();
            unsafe {
                std::ptr::swap(self.gen2.get(), self.inactive.get());
                [(*self.gen0.get()).take(), (*self.inactive.get()).take()]
            }
        };
        self.reset_gen0_blocks();

        #[cfg(feature = "heap_debug")]
        unsafe {
            self.debug_assert_post_collection_no_dead_refs();
        }
        profile.finish_phase(crate::gc_profile::HeapPhase::Reclaim);

        let forwarding = Forwarding {
            heap: self,
            from_space,
        };
        self.update_handles(&forwarding);

        self.gc_policy.after_full(
            scan.words
                .saturating_mul(size_of::<u64>())
                .saturating_add(scan.census.total()),
        );

        #[cfg(feature = "gc_profiling")]
        self.reset_gc_counter();

        profile.finish_phase(crate::gc_profile::HeapPhase::Bookkeeping);

        let profile = unsafe { profile.finish(self) };
        let stats = GcStats {
            live_count: scan.cells,
            collected_count,
            profile,
            live_payload_bytes: scan.census.total(),
        };
        (stats, remapped_roots, forwarding)
    }

    unsafe fn drop_dead_objects(&self) -> usize {
        unsafe { self.drop_uncopied(&[&*self.gen0.get(), &*self.gen2.get()]) }
    }

    pub(crate) unsafe fn drop_uncopied(&self, spaces: &[&CellSpace]) -> usize {
        let mut dead_cells = 0;
        let mut dead_objects = Vec::new();
        for space in spaces {
            space.for_each_cell(|cell| {
                if !unsafe { is_forwarded(cell) } {
                    dead_cells += 1;
                    if let CellBody::Object(object) = unsafe { CellBody::at(cell) } {
                        dead_objects.push(object);
                    }
                }
                unsafe { self.cell_words(cell) }
            });
        }
        for &object in &dead_objects {
            unsafe { std::ptr::drop_in_place(object) };
        }
        #[cfg(feature = "heap_debug")]
        for object in dead_objects {
            unsafe { object.write(Object::Tombstone) };
        }
        dead_cells
    }

    #[cfg(feature = "heap_debug")]
    unsafe fn debug_assert_post_collection_no_dead_refs(&self) {
        let mut refs = Vec::new();
        let mut record = |ptr: &mut HeapPtr| {
            if !ptr.is_null() {
                refs.push(*ptr);
            }
        };
        unsafe { &*self.gen2.get() }.for_each_cell(|cell| {
            match unsafe { CellBody::at(cell) } {
                CellBody::Object(object) => {
                    visit_refs(unsafe { &mut *object }, &mut record);
                }
                CellBody::Instance(instance) => {
                    visit_instance_refs(instance, &mut record);
                }
            }
            unsafe { self.cell_words(cell) }
        });
        for ptr in refs {
            let generation = self.generation_of(ptr);
            assert!(
                matches!(
                    generation,
                    crate::heap::Generation::CompileTime | crate::heap::Generation::Gen2
                ),
                "heap_debug: a post-collection Gen2 cell holds a reference to \
                 {ptr:?} in {generation:?} — the scan missed this reference",
            );
        }
    }
}

pub(crate) fn visit_instance_refs(
    instance: InstanceRef,
    visit: &mut impl FnMut(&mut HeapPtr),
) -> usize {
    let mut class = instance.class();
    visit(&mut class);
    unsafe { instance.set_class(class) };
    let layout = instance.layout();
    for slot in layout.value_slots() {
        let mut value = unsafe { instance.slot_value(slot) };
        visit_value(&mut value, visit);
        unsafe { instance.set_slot_value(slot, value) };
    }
    layout.words()
}

pub(crate) fn visit_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Closure(_)
        | Object::BoundMethod(_) => {
            visit_container_refs(obj, visit);
        }
        Object::Cell(_) | Object::Variant(_) | Object::Future(_) => visit_cell_refs(obj, visit),
        Object::Package(package) => visit_package_refs(package, visit),
        Object::Function(_)
        | Object::GenericFunction(_)
        | Object::ImplRule(_)
        | Object::Interface(_) => visit_callable_refs(obj, visit),
        Object::Class(_) | Object::Enum(_) | Object::TypeAlias(_) => visit_type_refs(obj, visit),
        Object::RustInstance(instance) => {
            visit(&mut instance.class);
            match &mut instance.payload {
                RustPayload::InterfaceWitness(witness) => visit(&mut witness.interface_ptr),
                RustPayload::Foreign(_)
                | RustPayload::DefaultHasher(_)
                | RustPayload::Sha256(_)
                | RustPayload::Aes256GcmSiv(_)
                | RustPayload::Aes128GcmSiv(_)
                | RustPayload::ChaCha20Poly1305(_)
                | RustPayload::XChaCha20Poly1305(_)
                | RustPayload::Regex(_)
                | RustPayload::CsvRecord(_)
                | RustPayload::Semaphore(_)
                | RustPayload::Permit(_)
                | RustPayload::Ticket(_)
                | RustPayload::CancelToken(_)
                | RustPayload::SpanId(_)
                | RustPayload::TraceOptions(_)
                | RustPayload::ReservedSpan(_)
                | RustPayload::File(_)
                | RustPayload::Glob(_)
                | RustPayload::OutputFormat(_)
                | RustPayload::Lock(_)
                | RustPayload::TcpStream(_)
                | RustPayload::TcpListener(_)
                | RustPayload::UdpSocket(_)
                | RustPayload::Xoshiro256PlusPlus(_)
                | RustPayload::ChaCha20(_)
                | RustPayload::CsvReader(_)
                | RustPayload::CsvWriter(_)
                | RustPayload::ClassBuilder(_)
                | RustPayload::ChildProcess(_)
                | RustPayload::ReadPipe(_)
                | RustPayload::WritePipe(_)
                | RustPayload::WebSocket(_)
                | RustPayload::HttpBody(_)
                | RustPayload::SseStream(_)
                | RustPayload::HttpServer(_)
                | RustPayload::TlsKeys(_)
                | RustPayload::HostValue(_)
                | RustPayload::Prompt(_) => {}
            }
        }
        Object::Instance
        | Object::HostClosure(_)
        | Object::Type(_)
        | Object::String(_)
        | Object::Bigint(_)
        | Object::Uint8Array(_)
        | Object::Float(_)
        | Object::Int(_)
        | Object::Tombstone => {}
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => {}
    }

    bex_vm_types::head_walk::visit_object_heads_mut(obj, &mut |head| {
        if head.is_resolved() {
            let mut ptr = head.ptr();
            visit(&mut ptr);
            head.forward_to(ptr);
        }
    });
}

fn visit_container_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Array(arr) => {
            for value in unsafe { arr.data_unchecked_mut() }.iter_mut() {
                visit_value(value, visit);
            }
        }
        Object::Map(map) => {
            for value in unsafe { map.data_unchecked_mut() }.trace_values_mut() {
                visit_value(value, visit);
            }
        }
        Object::Tuple(tuple) => {
            for value in tuple.values_mut() {
                visit_value(value, visit);
            }
        }
        Object::Closure(closure) => {
            visit(&mut closure.function);
            for value in &mut closure.captures {
                visit_value(value, visit);
            }
        }
        Object::BoundMethod(bm) => {
            visit(&mut bm.function);
            visit_value(&mut bm.receiver, visit);
        }
        _ => unreachable!("not a container"),
    }
}

fn visit_cell_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Cell(cell) => {
            let mut value = cell.load();
            visit_value(&mut value, visit);
            cell.store(value);
        }
        Object::Variant(var) => visit(&mut var.enm),
        Object::Future(fut) => {
            if let Some(value) = unsafe { fut.value_mut_for_fixup() } {
                visit_value(value, visit);
            }
        }
        _ => unreachable!("not a cell, variant or future"),
    }
}

fn visit_callable_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Function(function) => {
            visit(&mut function.owner);
            if !function.owner.as_ptr().is_null() {
                for value in &mut function.bytecode.resolved_constants {
                    visit_value(value, visit);
                }
            }
        }
        Object::GenericFunction(function) => visit(&mut function.runtime_package),
        Object::ImplRule(rule) => {
            visit(&mut rule.interface_head);
            rule.methods
                .values_mut()
                .for_each(|method| visit(&mut method.fqn));
        }
        Object::Interface(interface) => {
            visit(&mut interface.owner);
            if let Some(default) = &mut interface.structural_default {
                for (_, ptr) in &mut default.method_ptrs {
                    visit(ptr);
                }
            }
            interface
                .methods
                .iter_mut()
                .for_each(|method| visit(&mut method.default_fn));
        }
        _ => unreachable!("not a callable declaration"),
    }
}

fn visit_type_refs(obj: &mut Object, visit: &mut impl FnMut(&mut HeapPtr)) {
    match obj {
        Object::Class(class) => {
            class.owner.edges_mut().iter_mut().for_each(&mut *visit);
            class
                .methods
                .values_mut()
                .for_each(|method| visit(&mut method.function_ptr));
            if let Some(cleanup) = &mut class.cleanup {
                visit(&mut cleanup.function_ptr);
            }
        }
        Object::Enum(enm) => enm.owner.edges_mut().iter_mut().for_each(&mut *visit),
        Object::TypeAlias(alias) => visit(&mut alias.owner),
        _ => unreachable!("not a type declaration"),
    }
}

fn visit_package_refs(
    package: &mut bex_vm_types::types::Package,
    visit: &mut impl FnMut(&mut HeapPtr),
) {
    package
        .classes
        .values_mut()
        .chain(package.enums.values_mut())
        .chain(package.interfaces.values_mut())
        .chain(package.type_aliases.values_mut())
        .chain(package.edges.values_mut().map(|edge| &mut edge.target))
        .chain(package.init.iter_mut())
        .for_each(&mut *visit);
    if let Slots::Own { cells, .. } = &package.slots {
        for slot in cells.iter() {
            let mut value = slot.load();
            visit_value(&mut value, visit);
            slot.store(value);
        }
    }
    if let Objects::Own(objects) = &mut package.objects {
        objects.iter_mut().for_each(&mut *visit);
    }
    package.impl_rules = std::mem::take(&mut package.impl_rules)
        .into_iter()
        .map(|(mut interface, mut rules)| {
            visit(&mut interface);
            rules.iter_mut().for_each(&mut *visit);
            (interface, rules)
        })
        .collect();
}

fn visit_value(value: &mut Value, visit: &mut impl FnMut(&mut HeapPtr)) {
    if let Some(mut ptr) = value.as_object_ptr() {
        visit(&mut ptr);
        *value = Value::object(ptr);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use baml_type::RealizedTy;
    use bex_vm_types::{Field, Object, Value, types::Future};

    use super::*;
    use crate::Tlab;

    #[test]
    fn unhandled_error_scan_covers_chunk_edges_and_preserves_observation() {
        use bex_vm_types::types::{CancellationToken, FutureId};
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(heap.clone());
        for _ in 0..crate::cell_space::CHUNK_WORDS / OBJECT_CELL_WORDS - 1 {
            tlab.alloc_string(String::new());
        }
        let mut rooted = None;
        for id in 0..4 {
            let ptr = tlab.alloc_future(Future::pending(
                FutureId::from_usize(id),
                RealizedTy::unknown(),
                RealizedTy::unknown(),
                CancellationToken::new(),
            ));
            let Object::Future(future) = (unsafe { ptr.get() }) else {
                unreachable!()
            };
            assert!(unsafe { future.settle_error(Value::int(id as i64), vec![]) });
            if id == 2 {
                future.mark_observed();
            }
            if id == 3 {
                rooted = Some(ptr);
            }
        }
        let (_, _, _) = unsafe { heap.collect_garbage(&[rooted.unwrap()]) };
        let errors = heap.take_unhandled_spawn_errors();
        assert_eq!(
            errors
                .iter()
                .map(|e| e.future_id.as_usize())
                .collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert_eq!(
            errors.iter().map(|e| e.value).collect::<Vec<_>>(),
            vec![Value::int(0), Value::int(1)]
        );
        unsafe { heap.collect_garbage(&[]) };
        let errors = heap.take_unhandled_spawn_errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].future_id.as_usize(), 3);
        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_unhandled_spawn_errors().is_empty());
    }

    #[test]
    fn test_gc_empty_heap() {
        let heap = BexHeap::new(vec![]);

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[]) };

        assert_eq!(stats.live_count, 0);
        assert_eq!(stats.collected_count, 0);
        assert!(remapped.is_empty());
    }

    #[test]
    fn test_gc_preserves_compile_time_objects() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);

        let ct_ptr_0 = heap.compile_time_ptr(0);
        let ct_ptr_1 = heap.compile_time_ptr(1);

        let roots = vec![ct_ptr_0, ct_ptr_1];
        let (stats, remapped, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(remapped[0].as_ptr(), ct_ptr_0.as_ptr());
        assert_eq!(remapped[1].as_ptr(), ct_ptr_1.as_ptr());
        assert_eq!(stats.live_count, 0);
    }

    #[test]
    fn test_gc_collects_unreachable_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let _obj1 = tlab.alloc_string("obj1".to_string());
        let _obj2 = tlab.alloc_string("obj2".to_string());
        let _obj3 = tlab.alloc_string("obj3".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

        assert_eq!(stats.live_count, 0);
        assert!(stats.collected_count > 0);
    }

    #[cfg(feature = "heap_debug")]
    #[test]
    fn test_full_verify_panics_on_bad_variant() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        use crate::{HeapDebuggerConfig, heap_debugger::HeapVerifyMode};

        let compile_time = vec![Object::Enum(Box::new(bex_vm_types::Enum {
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("E")),
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            variants: vec![bex_vm_types::EnumVariant {
                name: "A".to_string(),
                description: None,
                alias: None,
                docstring: None,
                other: Default::default(),
                skip: false,
                json_rename: None,
            }],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        }))];
        let debug = HeapDebuggerConfig {
            enabled: true,
            verify: HeapVerifyMode::Full,
        };
        let heap = BexHeap::with_debug(compile_time, debug);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let enm_ptr = heap.compile_time_ptr(0);
        let _bad_variant = tlab.alloc(Object::Variant(bex_vm_types::types::Variant {
            enm: enm_ptr,
            index: 3,
        }));

        let result = catch_unwind(AssertUnwindSafe(|| {
            heap.verify_quick();
        }));
        assert!(result.is_err());
    }

    fn one_int_class() -> Object {
        Object::Class(Box::new(bex_vm_types::Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("C")),
            body: bex_vm_types::ClassBody::Fields(vec![bex_vm_types::ClassField {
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
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                redact: false,
            }]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            type_tag: baml_type::typetag::TypeTag::from_i64(100),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        }))
    }

    #[cfg(feature = "gc_profiling")]
    #[test]
    fn every_allocation_path_counts_one_new_object() {
        let heap = BexHeap::new(vec![one_int_class()]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        tlab.alloc_string("s".to_string());
        tlab.alloc_instance(class_ptr, vec![Value::int(1)]);
        tlab.alloc_instance_zeroed(class_ptr, Box::default());
        unsafe { tlab.alloc_plain_instance(class_ptr, [2]) };
        assert_eq!(heap.allocs_since_gc(), 4);
    }

    #[cfg(feature = "heap_debug")]
    #[test]
    fn instance_pointers_carry_the_heap_epoch_after_a_collection() {
        use crate::{HeapDebuggerConfig, heap_debugger::HeapVerifyMode};

        let debug = HeapDebuggerConfig {
            enabled: true,
            verify: HeapVerifyMode::Off,
        };
        let heap = BexHeap::with_debug(vec![one_int_class()], debug);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        let kept = tlab.alloc_instance(class_ptr, vec![Value::int(1)]);
        let (_, roots, forwarding) = unsafe { heap.collect_garbage(&[kept]) };
        drop(forwarding);
        tlab.invalidate();
        let epoch = heap.heap_epoch();
        assert!(epoch > 0);
        assert_eq!(roots[0].epoch(), epoch, "a moved instance");

        let fresh = tlab.alloc_instance(class_ptr, vec![Value::int(2)]);
        assert_eq!(fresh.epoch(), epoch, "a new instance");
        let zeroed = tlab.alloc_instance_zeroed(class_ptr, Box::default());
        assert_eq!(
            tlab.instance_ptr(zeroed).epoch(),
            epoch,
            "a zeroed instance"
        );
        let plain = unsafe { tlab.alloc_plain_instance(class_ptr, [3]) };
        assert_eq!(plain.epoch(), epoch, "a plain instance");
        for ptr in [roots[0], fresh, plain] {
            let _ = unsafe { heap.get_object(ptr) };
        }
    }

    #[test]
    fn an_instance_is_built_only_from_values_its_class_holds() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        let compile_time = vec![one_int_class()];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let class_ptr = heap.compile_time_ptr(0);

        for fields in [
            vec![Value::int(1), Value::int(2), Value::int(3)],
            vec![Value::bool(true)],
        ] {
            let built = catch_unwind(AssertUnwindSafe(|| tlab.alloc_instance(class_ptr, fields)));
            assert!(built.is_err());
        }
        let instance = tlab.alloc_instance(class_ptr, vec![Value::int(7)]);
        let instance = unsafe { InstanceRef::of(instance) }.unwrap();
        assert!(instance.store(0, Value::NULL).is_err());
        assert_eq!(instance.load(0), Field::Value(Value::int(7)));
    }

    #[test]
    fn test_gc_preserves_rooted_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("obj1".to_string());
        let obj2 = tlab.alloc_string("obj2".to_string());
        let _obj3 = tlab.alloc_string("obj3".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 2);
        assert!(stats.collected_count > 0);

        for new_ptr in &remapped {
            let obj = unsafe { new_ptr.get() };
            assert!(matches!(obj, Object::String(_)));
        }
    }

    #[test]
    fn test_gc_traces_array_references() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let str_obj = tlab.alloc_string("referenced".to_string());

        let arr = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(str_obj)],
        );

        let _unreferenced = tlab.alloc_string("unreferenced".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[arr]) };

        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 1);

        let new_arr_ptr = remapped[0];
        let arr_obj = unsafe { new_arr_ptr.get() };
        if let Object::Array(elements) = arr_obj {
            if let Some(str_ptr) = elements.get(0).and_then(|__v| __v.as_object_ptr()) {
                let str_obj = unsafe { str_ptr.get() };
                if let Object::String(s) = str_obj {
                    assert_eq!(s, "referenced");
                } else {
                    panic!("Expected String object");
                }
            } else {
                panic!("Expected Object value in array");
            }
        } else {
            panic!("Expected Array object");
        }
    }

    #[test]
    fn test_gc_space_swap() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj = tlab.alloc_string("test".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj]) };

        assert_eq!(stats.live_count, 1);
        assert_eq!(remapped.len(), 1);

        let [gen0_len, gen2_len] = heap.cell_counts();
        assert_eq!(gen0_len, 0, "Gen0 should be empty after full GC");
        assert_eq!(gen2_len, 1, "Gen2 should contain the survivor");
    }

    #[test]
    #[should_panic(expected = "handles must be passed as GC roots")]
    fn test_gc_panics_when_handle_not_in_roots() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj = tlab.alloc_string("test".to_string());
        let _handle = heap.create_handle(obj);

        let _ = unsafe { heap.collect_garbage(&[]) };
    }

    #[test]
    fn test_multiple_gc_cycles() {
        let heap = BexHeap::new(vec![]);

        for cycle in 0..5 {
            let mut tlab = Tlab::new(Arc::clone(&heap));

            for i in 0..100 {
                tlab.alloc_string(format!("cycle_{cycle}_obj_{i}"));
            }

            let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

            assert_eq!(stats.live_count, 0, "Cycle {cycle}: expected no survivors");
        }
    }

    #[test]
    fn test_compile_time_objects_never_collected() {
        let compile_time: Vec<Object> = vec![
            Object::String(bex_str::BexStr::from("builtin1")),
            Object::String(bex_str::BexStr::from("builtin2")),
        ];
        let heap = BexHeap::new(compile_time);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let _runtime = tlab.alloc_string("runtime".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[]) };

        let ct_ptr_0 = heap.compile_time_ptr(0);
        let ct_ptr_1 = heap.compile_time_ptr(1);
        let obj0 = unsafe { ct_ptr_0.get() };
        let obj1 = unsafe { ct_ptr_1.get() };

        match (obj0, obj1) {
            (Object::String(s0), Object::String(s1)) => {
                assert_eq!(s0, "builtin1");
                assert_eq!(s1, "builtin2");
            }
            _ => panic!("Expected String objects"),
        }

        assert_eq!(stats.live_count, 0);
    }

    #[test]
    fn test_gc_traces_and_forwards_structural_map_keys() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let leaf = tlab.alloc_string("key leaf");
        let key = tlab.alloc_array(baml_type::RealizedTy::string(), vec![Value::object(leaf)]);
        let map = tlab.alloc(Object::Map(bex_vm_types::types::Map::new(
            baml_type::RealizedTy::unknown(),
            baml_type::RealizedTy::int(),
            bex_vm_types::MapData::from_hashed_entries([(17, Value::object(key), Value::int(42))]),
        )));
        let (stats, roots, _) = unsafe { heap.collect_garbage(&[map]) };
        assert_eq!(stats.live_count, 3);
        let Object::Map(map) = (unsafe { roots[0].get() }) else {
            panic!("expected map");
        };
        let (_, entries) = map.snapshot_bucket(17);
        assert_eq!(entries[0].1.value, Value::int(42));
        let Object::Array(key) = (unsafe { entries[0].1.key.as_object_ptr().unwrap().get() })
        else {
            panic!("expected array key");
        };
        let Object::String(leaf) = (unsafe { key.get(0).unwrap().as_object_ptr().unwrap().get() })
        else {
            panic!("expected key leaf");
        };
        assert_eq!(leaf, "key leaf");
    }

    #[test]
    fn test_gc_with_map_references() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let str_obj = tlab.alloc_string("value".to_string());

        let mut map = indexmap::IndexMap::new();
        map.insert(bex_str::BexStr::from("key"), Value::object(str_obj));
        let map_obj = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map,
        );

        let _garbage = tlab.alloc_string("garbage".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[map_obj]) };

        assert_eq!(stats.live_count, 3);
        assert_eq!(remapped.len(), 1);

        let new_map_ptr = remapped[0];
        let map_result = unsafe { new_map_ptr.get() };
        if let Object::Map(m) = map_result {
            let entries = m.snapshot_entries();
            assert!(
                matches!(unsafe { entries[0].0.as_object_ptr().unwrap().get() }, Object::String(key) if key == "key")
            );
            if let Some(str_ptr) = entries[0].1.as_object_ptr() {
                let str_result = unsafe { str_ptr.get() };
                if let Object::String(s) = str_result {
                    assert_eq!(s, "value");
                } else {
                    panic!("Expected String object");
                }
            } else {
                panic!("Expected Object value in map");
            }
        } else {
            panic!("Expected Map object");
        }
    }

    #[test]
    fn test_miri_stack_forwarding_after_gc() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let mut simulated_stack: Vec<Value> = Vec::new();

        let obj1 = tlab.alloc_string("stack_value_1".to_string());
        let obj2 = tlab.alloc_string("stack_value_2".to_string());
        let obj3 = tlab.alloc_string("stack_value_3".to_string());

        simulated_stack.push(Value::object(obj1));
        simulated_stack.push(Value::int(42));
        simulated_stack.push(Value::object(obj2));
        simulated_stack.push(Value::NULL);
        simulated_stack.push(Value::object(obj3));

        let _garbage1 = tlab.alloc_string("garbage1".to_string());
        let _garbage2 = tlab.alloc_string("garbage2".to_string());

        let roots: Vec<HeapPtr> = simulated_stack
            .iter()
            .filter_map(Value::as_object_ptr)
            .collect();

        assert_eq!(roots.len(), 3);

        let (stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 3);
        assert!(stats.collected_count >= 2);

        for value in &mut simulated_stack {
            if let Some(ptr) = value.as_object_ptr()
                && let Some(new_ptr) = forwarding.get(ptr)
            {
                *value = Value::object(new_ptr);
            }
        }

        for value in &simulated_stack {
            match value.kind() {
                bex_vm_types::ValueKind::Object(ptr) => {
                    let obj = unsafe { ptr.get() };
                    match obj {
                        Object::String(s) => {
                            assert!(s.starts_with("stack_value_"));
                        }
                        _ => panic!("Expected String object"),
                    }
                }
                bex_vm_types::ValueKind::Int(n) => assert_eq!(n, 42),
                bex_vm_types::ValueKind::Null => {}
                _ => panic!("Unexpected value type"),
            }
        }
    }

    #[test]
    fn test_miri_deep_reference_chain_forwarding() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let leaf_str = tlab.alloc_string("leaf".to_string());

        let inner_array = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(leaf_str)],
        );

        let mut map = indexmap::IndexMap::new();
        map.insert(bex_str::BexStr::from("nested"), Value::object(inner_array));
        let middle_map = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map,
        );

        let outer_array = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(middle_map)],
        );

        let _g1 = tlab.alloc_string("garbage".to_string());
        let _g2 = tlab.alloc_string("more_garbage".to_string());

        let (stats, remapped, _forwarding) = unsafe { heap.collect_garbage(&[outer_array]) };

        assert_eq!(stats.live_count, 5);
        assert!(stats.collected_count >= 2);

        let new_outer = remapped[0];
        let outer_obj = unsafe { new_outer.get() };

        if let Object::Array(arr) = outer_obj
            && let Some(map_ptr) = arr.get(0).and_then(|v| v.as_object_ptr())
        {
            let map_obj = unsafe { map_ptr.get() };
            if let Object::Map(m) = map_obj
                && let Some(inner_arr_ptr) = m.snapshot_entries()[0].1.as_object_ptr()
            {
                let inner_arr_obj = unsafe { inner_arr_ptr.get() };
                if let Object::Array(inner_arr) = inner_arr_obj
                    && let Some(str_ptr) = inner_arr.get(0).and_then(|__v| __v.as_object_ptr())
                {
                    let str_obj = unsafe { str_ptr.get() };
                    if let Object::String(s) = str_obj {
                        assert_eq!(s, "leaf");
                        return;
                    }
                }
            }
        }
        panic!("Reference chain broken after GC");
    }

    #[test]
    fn test_miri_multiple_gc_cycles_with_changing_roots() {
        let heap = BexHeap::new(vec![]);

        let mut persistent_roots: Vec<HeapPtr> = Vec::new();

        for cycle in 0..5 {
            let mut tlab = Tlab::new(Arc::clone(&heap));

            let new_obj = tlab.alloc_string(format!("cycle_{cycle}_persistent"));
            persistent_roots.push(new_obj);

            for i in 0..10 {
                tlab.alloc_string(format!("cycle_{cycle}_garbage_{i}"));
            }

            let (stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&persistent_roots) };

            for root in &mut persistent_roots {
                if let Some(new_ptr) = forwarding.get(*root) {
                    *root = new_ptr;
                }
            }

            assert_eq!(
                stats.live_count,
                cycle + 1,
                "Cycle {cycle}: expected {} survivors",
                cycle + 1
            );

            for (i, root) in persistent_roots.iter().enumerate() {
                let obj = unsafe { root.get() };
                if let Object::String(s) = obj {
                    assert!(s.starts_with(&format!("cycle_{i}_persistent")));
                } else {
                    panic!("Expected String object for root {i}");
                }
            }
        }
    }

    #[test]
    fn test_miri_active_space_swap() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("object1".to_string());
        let obj2 = tlab.alloc_string("object2".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);

        assert_eq!(heap.cell_counts(), [0, 2]);

        for ptr in &remapped {
            assert!(matches!(unsafe { ptr.get() }, Object::String(_)));
        }

        let (stats2, remapped2, _) = unsafe { heap.collect_garbage(&remapped) };

        assert_eq!(stats2.live_count, 2);

        assert_eq!(heap.cell_counts(), [0, 2]);

        for ptr in &remapped2 {
            assert!(matches!(unsafe { ptr.get() }, Object::String(_)));
        }
    }

    #[test]
    fn test_miri_handle_table_concurrent_access() {
        use bex_external_types::WeakHeapRef;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("handle_obj_1".to_string());
        let obj2 = tlab.alloc_string("handle_obj_2".to_string());
        let _obj3 = tlab.alloc_string("no_handle".to_string());

        let handle1 = heap.create_handle(obj1);
        let handle2 = heap.create_handle(obj2);

        let resolved1 = heap.resolve_handle_ptr(handle1.slab_key()).unwrap();
        let resolved2 = heap.resolve_handle_ptr(handle2.slab_key()).unwrap();
        assert_eq!(resolved1, obj1);
        assert_eq!(resolved2, obj2);

        let roots = heap.collect_handle_roots();
        let (stats, _, forwarding) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        assert!(stats.collected_count > 0);

        let new1_ptr = heap.resolve_handle_ptr(handle1.slab_key()).unwrap();
        let new2_ptr = heap.resolve_handle_ptr(handle2.slab_key()).unwrap();

        if let Some(expected) = forwarding.get(obj1) {
            assert_eq!(new1_ptr, expected);
        }
        if let Some(expected) = forwarding.get(obj2) {
            assert_eq!(new2_ptr, expected);
        }

        assert!(matches!(unsafe { new1_ptr.get() }, Object::String(s) if s == "handle_obj_1"));
    }

    #[test]
    fn test_generation_of_tlab_allocates_into_gen0() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("nursery_1".to_string());
        let obj2 = tlab.alloc_string("nursery_2".to_string());

        assert_eq!(
            heap.generation_of(obj1),
            Generation::Gen0,
            "fresh allocation should be in Gen0"
        );
        assert_eq!(
            heap.generation_of(obj2),
            Generation::Gen0,
            "fresh allocation should be in Gen0"
        );
    }

    #[test]
    fn test_generation_of_survivors_in_gen2_after_gc() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let obj1 = tlab.alloc_string("survivor_1".to_string());
        let obj2 = tlab.alloc_string("survivor_2".to_string());
        let _garbage = tlab.alloc_string("garbage".to_string());

        let (stats, remapped, _) = unsafe { heap.collect_garbage(&[obj1, obj2]) };

        assert_eq!(stats.live_count, 2);
        assert_eq!(remapped.len(), 2);

        for ptr in &remapped {
            assert_eq!(
                heap.generation_of(*ptr),
                Generation::Gen2,
                "survivors should be in Gen2 after full GC"
            );
        }

        let [gen0_len, _] = heap.cell_counts();
        assert_eq!(gen0_len, 0, "Gen0 should be empty after full GC");

        tlab.invalidate();

        let post_gc = tlab.alloc_string("post_gc".to_string());
        assert_eq!(
            heap.generation_of(post_gc),
            Generation::Gen0,
            "allocations after GC should still land in Gen0"
        );
    }

    #[test]
    fn test_generation_of_compile_time() {
        use crate::heap::Generation;

        let heap = BexHeap::new(vec![Object::String(bex_str::BexStr::from("builtin"))]);
        let ct_ptr = heap.compile_time_ptr(0);
        assert_eq!(heap.generation_of(ct_ptr), Generation::CompileTime);
    }

    #[test]
    fn test_gc_traces_instance_class_and_fields() {
        use baml_type::Name;
        use bex_vm_types::Class;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("TestClass")),
            body: bex_vm_types::ClassBody::Fields(vec![
                class_field("name", bex_vm_types::RuntimeTy::String),
                class_field("count", bex_vm_types::RuntimeTy::Int),
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        let field_str = tlab.alloc_string("field_value".to_string());
        let inst_ptr =
            tlab.alloc_instance(class_ptr, vec![Value::object(field_str), Value::int(42)]);

        let roots = vec![inst_ptr];
        let (stats, new_roots, _fwd) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 3);

        let inst_ptr = new_roots[0];
        let inst = unsafe { InstanceRef::of(inst_ptr) }.expect("an instance");
        assert_eq!(inst.field_len(), 2);
        assert!(inst.load_value(0).is_object());
        assert_eq!(inst.load_value(1), Value::int(42));

        assert_eq!(inst.class_object().path.name.as_str(), "TestClass");
    }

    #[test]
    fn test_gc_traces_variant_enum() {
        use baml_type::Name;
        use bex_vm_types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Color")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));
        let var_ptr = tlab.alloc_variant(enum_ptr, 1);

        let roots = vec![var_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        let var_ptr = new_roots[0];
        let Object::Variant(v) = (unsafe { var_ptr.get() }) else {
            panic!("not variant")
        };
        assert_eq!(v.index, 1);
        let Object::Enum(e) = (unsafe { v.enm.get() }) else {
            panic!("not enum")
        };
        assert_eq!(e.path.name.as_str(), "Color");
    }

    #[test]
    fn test_gc_traces_closure_function_and_captures() {
        use bex_vm_types::types::Closure;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let func_ptr = tlab.alloc_string("placeholder_func".to_string());
        let captured = tlab.alloc_string("captured_value".to_string());
        let closure_ptr = tlab.alloc(Object::Closure(Closure {
            function: func_ptr,
            captures: Box::new([Value::object(captured), Value::int(7)]),
            captured_type_args: Box::new([]),
            identity_id: bex_vm_types::IdentityId::new(),
        }));

        let roots = vec![closure_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 3);
        let clo = new_roots[0];
        let Object::Closure(c) = (unsafe { clo.get() }) else {
            panic!("not closure")
        };
        assert_eq!(c.captures.len(), 2);
        assert!(c.captures[0].is_object());
        assert_eq!(c.captures[1], Value::int(7));
    }

    #[test]
    fn test_gc_traces_cell_value() {
        use bex_vm_types::types::Cell;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let inner = tlab.alloc_string("cell_content".to_string());
        let cell_ptr = tlab.alloc(Object::Cell(Cell::new(Value::object(inner))));

        let roots = vec![cell_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        let Object::Cell(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not cell")
        };
        let Some(inner_ptr) = c.load().as_object_ptr() else {
            panic!("not object value")
        };
        let Object::String(s) = (unsafe { inner_ptr.get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "cell_content");
    }

    #[test]
    fn test_gc_traces_cell_with_primitive_value() {
        use bex_vm_types::types::Cell;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let cell_ptr = tlab.alloc(Object::Cell(Cell::new(Value::int(42))));
        let roots = vec![cell_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 1);
        let Object::Cell(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not cell")
        };
        assert_eq!(c.load(), Value::int(42));
    }

    #[test]
    fn test_gc_traces_future_ready_object() {
        use bex_vm_types::{Future, FutureRead, types::FutureId};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let result = tlab.alloc_string("result".to_string());
        let future_ptr = tlab.alloc(Object::Future(Future::pending(
            FutureId::from_usize(0),
            RealizedTy::unknown(),
            RealizedTy::unknown(),
            bex_vm_types::types::CancellationToken::new(),
        )));
        let Object::Future(future) = (unsafe { future_ptr.get() }) else {
            panic!("expected Object::Future");
        };
        let ok = unsafe { future.settle_ready(Value::object(result)) };
        assert!(ok);

        let roots = vec![future_ptr];
        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2);
        let Object::Future(fut) = (unsafe { new_roots[0].get() }) else {
            panic!("not Future")
        };
        let FutureRead::Ready(v) = fut.read() else {
            panic!("not Future::Ready")
        };
        let Some(r) = v.as_object_ptr() else {
            panic!("not Future::Ready(Object)")
        };
        let Object::String(s) = (unsafe { r.get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "result");
    }

    #[test]
    fn test_gc_traces_future_ready_primitive() {
        use bex_vm_types::{Future, types::FutureId};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let future_ptr = tlab.alloc(Object::Future(Future::pending(
            FutureId::from_usize(0),
            RealizedTy::unknown(),
            RealizedTy::unknown(),
            bex_vm_types::types::CancellationToken::new(),
        )));
        let Object::Future(future) = (unsafe { future_ptr.get() }) else {
            panic!("expected Object::Future");
        };
        let ok = unsafe { future.settle_ready(Value::int(99)) };
        assert!(ok);
        let roots = vec![future_ptr];
        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 1);
    }

    #[test]
    fn test_gc_leaf_string_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc_string("hello world".to_string());

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::String(s) = (unsafe { new_roots[0].get() }) else {
            panic!("not string")
        };
        assert_eq!(s, "hello world");
    }

    #[test]
    fn test_gc_leaf_uint8array_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Uint8Array(vec![1, 2, 3, 255].into()));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Uint8Array(v) = (unsafe { new_roots[0].get() }) else {
            panic!("not uint8array")
        };
        assert_eq!(v.lock().as_slice(), &[1u8, 2, 3, 255]);
    }

    #[test]
    fn test_gc_leaf_class_preserved() {
        use baml_type::Name;
        use bex_vm_types::Class;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("MyClass")),
            body: bex_vm_types::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(42),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Class(c) = (unsafe { new_roots[0].get() }) else {
            panic!("not class")
        };
        assert_eq!(c.path.name.as_str(), "MyClass");
        assert_eq!(c.type_tag, baml_type::typetag::TypeTag::from_i64(42));
    }

    #[test]
    fn test_gc_leaf_enum_preserved() {
        use baml_type::Name;
        use bex_vm_types::Enum;

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Status")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Enum(e) = (unsafe { new_roots[0].get() }) else {
            panic!("not enum")
        };
        assert_eq!(e.path.name.as_str(), "Status");
    }

    #[test]
    fn test_gc_leaf_type_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let value = bex_vm_types::types::TypeValue::new(baml_type::RealizedTy::int());
        let ptr = tlab.alloc(Object::Type(Box::new(value.clone())));

        let (_, new_roots, _) = unsafe { heap.collect_garbage(&[ptr]) };
        let Object::Type(tv) = (unsafe { new_roots[0].get() }) else {
            panic!("not type")
        };
        assert_eq!(tv.ty, value.ty);
    }

    #[test]
    fn test_gc_traces_runtime_enum_definition_reached_through_a_head() {
        use baml_type::Name;
        use bex_vm_types::{Enum, EnumVariant, TypeHead, types::TypeValue};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let type_name = bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Category"));
        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            path: type_name.clone(),
            variants: vec![EnumVariant {
                name: "RED".to_string(),
                description: Some("warm".to_string()),
                alias: Some("k7".to_string()),
                docstring: None,
                other: Default::default(),
                skip: false,
                json_rename: None,
            }],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            type_tag,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));
        let type_ptr = tlab.alloc_type(TypeValue::new(RealizedTy::Enum(TypeHead::new(
            enum_ptr, type_tag,
        ))));

        let (_, roots, _) = unsafe { heap.collect_garbage(&[type_ptr]) };
        let (stats, roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 2, "only the type and enum should survive");
        let Object::Type(type_value) = (unsafe { roots[0].get() }) else {
            panic!("root was not the runtime type value")
        };
        let RealizedTy::Enum(head) = &type_value.ty else {
            panic!("the type value no longer wraps an enum type")
        };
        assert_eq!(head.tag(), type_tag, "a move must not change identity");
        let Object::Enum(enm) = (unsafe { head.ptr().get() }) else {
            panic!("the head did not land on an enum")
        };
        assert_eq!(enm.path, type_name);
        assert_eq!(enm.variants[0].name, "RED");
        assert_eq!(enm.variants[0].alias.as_deref(), Some("k7"));
    }

    #[test]
    fn test_gc_traces_runtime_class_definition_reached_through_a_head() {
        use baml_type::Name;
        use bex_vm_types::{Class, ClassField, TypeHead, types::TypeValue};

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let type_name = bex_vm_types::types::LocalName::new(Vec::new(), Name::new("VisitNote"));
        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: type_name.clone(),
            body: bex_vm_types::ClassBody::Fields(vec![ClassField {
                name: "height_cm".to_string(),
                field_type: bex_vm_types::RuntimeTy::Int,
                field_template: bex_vm_types::TyTemplate::from(RealizedTy::int()),
                description: Some("height in centimeters".to_string()),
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
            }]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        let type_ptr = tlab.alloc_type(TypeValue::new(RealizedTy::Class(
            TypeHead::new(class_ptr, type_tag),
            Box::new([]),
        )));

        let (_, roots, _) = unsafe { heap.collect_garbage(&[type_ptr]) };
        let (stats, roots, _) = unsafe { heap.collect_garbage(&roots) };

        assert_eq!(
            stats.live_count, 2,
            "only the type and class should survive"
        );
        let Object::Type(type_value) = (unsafe { roots[0].get() }) else {
            panic!("root was not the runtime type value")
        };
        let RealizedTy::Class(head, _) = &type_value.ty else {
            panic!("the type value no longer wraps a class type")
        };
        assert_eq!(head.tag(), type_tag, "a move must not change identity");
        let Object::Class(class) = (unsafe { head.ptr().get() }) else {
            panic!("the head did not land on a class")
        };
        assert_eq!(class.path, type_name);
        assert_eq!(class.instance_fields()[0].name, "height_cm");
        assert_eq!(
            class.instance_fields()[0].description.as_deref(),
            Some("height in centimeters")
        );
    }

    #[test]
    fn test_gc_empty_containers_preserved() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let arr = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]);
        let map = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            indexmap::IndexMap::new(),
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[arr, map]) };
        assert_eq!(stats.live_count, 2);
        let Object::Array(a) = (unsafe { new_roots[0].get() }) else {
            panic!("not array")
        };
        assert!(a.is_empty());
        let Object::Map(m) = (unsafe { new_roots[1].get() }) else {
            panic!("not map")
        };
        assert!(m.is_empty());
    }

    #[test]
    fn test_gc_linear_chain_four_deep() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let a = tlab.alloc_string("a".to_string());
        let b = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(a)]);
        let c = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(b)]);
        let d = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(c)]);

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[d]) };
        assert_eq!(stats.live_count, 4);

        let Object::Array(d_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array at d")
        };
        let Some(c_ptr) = d_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("d[0] not object")
        };
        let Object::Array(c_arr) = (unsafe { c_ptr.get() }) else {
            panic!("not array at c")
        };
        let Some(b_ptr) = c_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("c[0] not object")
        };
        let Object::Array(b_arr) = (unsafe { b_ptr.get() }) else {
            panic!("not array at b")
        };
        let Some(a_ptr) = b_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        let Object::String(s) = (unsafe { a_ptr.get() }) else {
            panic!("not string at a")
        };
        assert_eq!(s, "a");
    }

    #[test]
    fn test_gc_fan_out() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let children: Vec<Value> = (0..5)
            .map(|i| Value::object(tlab.alloc_string(format!("child_{i}"))))
            .collect();
        let parent = tlab.alloc_array(baml_type::RealizedTy::unknown(), children);

        let _garbage = tlab.alloc_string("garbage".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[parent]) };
        assert_eq!(stats.live_count, 6);
        assert!(stats.collected_count >= 1);
    }

    #[test]
    fn test_gc_fan_in_shared_child() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let shared = tlab.alloc_string("shared".to_string());
        let parent_a = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(shared)],
        );
        let parent_b = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(shared)],
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[parent_a, parent_b]) };
        assert_eq!(stats.live_count, 3);

        let Object::Array(a) = (unsafe { new_roots[0].get() }) else {
            panic!("not array a")
        };
        let Object::Array(b) = (unsafe { new_roots[1].get() }) else {
            panic!("not array b")
        };
        let Some(a_child) = a.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("a[0] not object")
        };
        let Some(b_child) = b.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        assert_eq!(
            a_child, b_child,
            "shared child should have same forwarded pointer"
        );
    }

    #[test]
    fn test_gc_diamond_reference() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let d = tlab.alloc_string("diamond_bottom".to_string());
        let b = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(d)]);
        let c = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(d)]);
        let root = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(b), Value::object(c)],
        );

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[root]) };
        assert_eq!(stats.live_count, 4);

        let Object::Array(root_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array root")
        };
        let Some(b_ptr) = root_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("root[0] not object")
        };
        let Some(c_ptr) = root_arr.get(1).and_then(|__v| __v.as_object_ptr()) else {
            panic!("root[1] not object")
        };
        let Object::Array(b_arr) = (unsafe { b_ptr.get() }) else {
            panic!("not array b")
        };
        let Object::Array(c_arr) = (unsafe { c_ptr.get() }) else {
            panic!("not array c")
        };
        let Some(d_from_b) = b_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("b[0] not object")
        };
        let Some(d_from_c) = c_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("c[0] not object")
        };
        assert_eq!(
            d_from_b, d_from_c,
            "diamond bottom should be the same forwarded pointer"
        );
    }

    #[test]
    fn test_gc_cycle_two_objects() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let a = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]);
        let b = tlab.alloc(Object::Cell(bex_vm_types::types::Cell::new(Value::object(
            a,
        ))));
        unsafe {
            *a.get_mut() = Object::Array(bex_vm_types::types::Array::new(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(b)],
            ));
        }

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[a]) };
        assert_eq!(stats.live_count, 2);

        let Object::Array(a_arr) = (unsafe { new_roots[0].get() }) else {
            panic!("not array a")
        };
        let Some(b_ptr) = a_arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("a[0] not object")
        };
        let Object::Cell(cell) = (unsafe { b_ptr.get() }) else {
            panic!("not cell b")
        };
        let Some(a_back) = cell.load().as_object_ptr() else {
            panic!("cell.value not object")
        };
        assert_eq!(
            a_back, new_roots[0],
            "cycle back-pointer should point to forwarded A"
        );
    }

    #[test]
    fn test_gc_unreachable_island_collected() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let x = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![]);
        let y = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(x)]);
        let z = tlab.alloc_array(baml_type::RealizedTy::unknown(), vec![Value::object(y)]);
        unsafe {
            *x.get_mut() = Object::Array(bex_vm_types::types::Array::new(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(z)],
            ));
        }

        let rooted = tlab.alloc_string("survivor".to_string());

        let (stats, _, _) = unsafe { heap.collect_garbage(&[rooted]) };
        assert_eq!(stats.live_count, 1);
        assert!(stats.collected_count >= 3);
    }

    #[test]
    fn test_gc_deep_chain_100() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let mut current = tlab.alloc_string("leaf".to_string());
        for _ in 0..99 {
            current = tlab.alloc_array(
                baml_type::RealizedTy::unknown(),
                vec![Value::object(current)],
            );
        }

        let (stats, _, _) = unsafe { heap.collect_garbage(&[current]) };
        assert_eq!(stats.live_count, 100);
    }

    #[test]
    fn test_gc_duplicate_roots() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let ptr = tlab.alloc_string("dup".to_string());

        let (stats, new_roots, _) = unsafe { heap.collect_garbage(&[ptr, ptr]) };
        assert_eq!(stats.live_count, 1);
        assert_eq!(
            new_roots[0], new_roots[1],
            "both duplicate roots should map to the same forwarded pointer"
        );
    }

    #[test]
    fn test_generation_of_compile_time_with_empty_vec() {
        use crate::heap::Generation;
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let ptr = tlab.alloc_string("runtime".to_string());
        assert_eq!(heap.generation_of(ptr), Generation::Gen0);
        assert!(!heap.is_compile_time_ptr(ptr));
    }

    #[test]
    fn test_tracing_and_fixup_consistency_all_variants() {
        use baml_type::Name;
        use bex_vm_types::{
            Class, Enum,
            types::{Cell, Closure, Variant},
        };

        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let leaf_string = tlab.alloc_string("leaf_string".to_string());
        let leaf_for_array = tlab.alloc_string("in_array".to_string());
        let leaf_for_map = tlab.alloc_string("in_map".to_string());
        let leaf_for_closure_cap = tlab.alloc_string("closure_cap".to_string());
        let leaf_for_cell = tlab.alloc_string("cell_value".to_string());

        let leaf_func = tlab.alloc_string("func_placeholder".to_string());

        let array_container = tlab.alloc_array(
            baml_type::RealizedTy::unknown(),
            vec![Value::object(leaf_for_array)],
        );

        let mut map_data = indexmap::IndexMap::new();
        map_data.insert(bex_str::BexStr::from("k"), Value::object(leaf_for_map));
        let map_container = tlab.alloc_map(
            baml_type::RealizedTy::string(),
            baml_type::RealizedTy::unknown(),
            map_data,
        );

        let closure_container = tlab.alloc(Object::Closure(Closure {
            function: leaf_func,
            captures: Box::new([Value::object(leaf_for_closure_cap), Value::int(7)]),
            captured_type_args: Box::new([]),
            identity_id: bex_vm_types::IdentityId::new(),
        }));

        let cell_container = tlab.alloc(Object::Cell(Cell::new(Value::object(leaf_for_cell))));

        let class_ptr = tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("T")),
            body: bex_vm_types::ClassBody::Fields(vec![class_field(
                "leaf",
                bex_vm_types::RuntimeTy::String,
            )]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        let instance_container = tlab.alloc_instance(class_ptr, vec![Value::object(leaf_string)]);

        let enum_ptr = tlab.alloc(Object::Enum(Box::new(Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("E")),
            variants: vec![],
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));
        let variant_container = tlab.alloc(Object::Variant(Variant {
            enm: enum_ptr,
            index: 0,
        }));

        let roots = vec![
            array_container,
            map_container,
            closure_container,
            cell_container,
            instance_container,
            variant_container,
        ];

        let (stats, new_roots, _fwd) = unsafe { heap.collect_garbage(&roots) };

        assert!(
            stats.live_count >= 11,
            "expected at least 11 live objects; got {}",
            stats.live_count
        );

        let Object::Array(arr) = (unsafe { new_roots[0].get() }) else {
            panic!("new_roots[0] not Array")
        };
        let Some(arr_leaf) = arr.get(0).and_then(|__v| __v.as_object_ptr()) else {
            panic!("arr[0] not Object")
        };
        let Object::String(s) = (unsafe { arr_leaf.get() }) else {
            panic!("arr leaf not String")
        };
        assert_eq!(s, "in_array");

        let Object::Map(m) = (unsafe { new_roots[1].get() }) else {
            panic!("new_roots[1] not Map")
        };
        let Some(map_leaf) = m.snapshot_entries()[0].1.as_object_ptr() else {
            panic!("map[\"k\"] not Object")
        };
        let Object::String(s) = (unsafe { map_leaf.get() }) else {
            panic!("map leaf not String")
        };
        assert_eq!(s, "in_map");

        let Object::Closure(clo) = (unsafe { new_roots[2].get() }) else {
            panic!("new_roots[2] not Closure")
        };
        let Some(cap_leaf) = clo.captures.first().and_then(|v| v.as_object_ptr()) else {
            panic!("capture[0] not Object")
        };
        let Object::String(s) = (unsafe { cap_leaf.get() }) else {
            panic!("closure capture leaf not String")
        };
        assert_eq!(s, "closure_cap");

        let Object::Cell(cell) = (unsafe { new_roots[3].get() }) else {
            panic!("new_roots[3] not Cell")
        };
        let Some(cell_leaf) = cell.load().as_object_ptr() else {
            panic!("cell.value not Object")
        };
        let Object::String(s) = (unsafe { cell_leaf.get() }) else {
            panic!("cell leaf not String")
        };
        assert_eq!(s, "cell_value");

        let inst = unsafe { InstanceRef::of(new_roots[4]) }.expect("new_roots[4] not an instance");
        let Some(inst_leaf) = inst.load_value(0).as_object_ptr() else {
            panic!("instance field 0 not Object")
        };
        let Object::String(s) = (unsafe { inst_leaf.get() }) else {
            panic!("instance field leaf not String")
        };
        assert_eq!(s, "leaf_string");

        let Object::Variant(var) = (unsafe { new_roots[5].get() }) else {
            panic!("new_roots[5] not Variant")
        };
        let Object::Enum(e) = (unsafe { var.enm.get() }) else {
            panic!("variant.enm not Enum")
        };
        assert_eq!(e.path.name.as_str(), "E");
    }

    #[test]
    fn test_census_matches_an_independent_measurement_of_survivors() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let text = bex_str::BexStr::from("x".repeat(100_000));
        let clone_a = tlab.alloc_string(text.clone());
        let clone_b = tlab.alloc_string(text.clone());
        let slice = tlab.alloc_string(text.byte_slice(10..5_000));
        let rope = tlab.alloc_string(bex_str::BexStr::concat(
            text,
            bex_str::BexStr::from("y".repeat(1_000)),
        ));

        let mut elements = Vec::with_capacity(1_000);
        elements.push(Value::int(1));
        let array = tlab.alloc_array(RealizedTy::int(), elements);
        let bytes = tlab.alloc_uint8array(vec![0; 10_000]);
        let map = tlab.alloc_map(
            RealizedTy::string(),
            RealizedTy::int(),
            indexmap::IndexMap::from([(bex_str::BexStr::from("key"), Value::int(1))]),
        );
        let bigint = Arc::new(num_bigint::BigInt::from(1u8) << 80_000);
        let bigint_a = tlab.alloc(Object::Bigint(Arc::clone(&bigint)));
        let bigint_b = tlab.alloc(Object::Bigint(bigint));

        tlab.alloc_uint8array(vec![0; 1_000_000]);
        tlab.alloc_string("z".repeat(500_000));

        let roots = [
            clone_a, clone_b, slice, rope, array, bytes, map, bigint_a, bigint_b,
        ];
        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };

        let mut independent = Meter::census();
        for object in heap.gen2_objects() {
            unsafe { &mut *object }.measure(&mut independent);
        }
        assert_eq!(stats.live_payload_bytes, independent.total());

        let floor = 1_000 * size_of::<Value>() + 10_000 + 100_000 + 10_000;
        assert!(independent.total() >= floor, "{}", independent.total());
        assert!(
            independent.total() < floor + 500_000,
            "{} bytes includes payload that died",
            independent.total()
        );
    }

    #[test]
    fn test_census_counts_capacity_and_shared_text_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));

        let mut elements = Vec::with_capacity(1_000);
        elements.push(Value::int(1));
        let array = tlab.alloc_array(RealizedTy::int(), elements);
        tlab.alloc_uint8array(vec![0; 1_000_000]);

        let (_, roots, _) = unsafe { heap.collect_garbage(&[array]) };
        tlab.invalidate();

        let (stats, _, _) = unsafe { heap.collect_garbage(&roots) };
        tlab.invalidate();
        assert_eq!(
            stats.live_payload_bytes,
            size_of::<bex_vm_types::RealizedTy>() + 1_000 * size_of::<Value>()
        );

        let text = bex_str::BexStr::from("x".repeat(100_000));
        let whole = text.unshared_heap_bytes();
        let strings = [
            tlab.alloc_string(text.clone()),
            tlab.alloc_string(text.clone()),
            tlab.alloc_string(text),
        ];
        let (stats, _, _) = unsafe { heap.collect_garbage(&strings) };
        let payload = stats.live_payload_bytes;
        assert!(payload >= whole, "{payload} < {whole}");
        assert!(
            payload < whole + strings.len(),
            "{payload} counts the buffer more than once"
        );
    }
    thread_local! {
        pub(super) static FINALIZER_SCAN_VISITS: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    fn class_object(finalizer: Option<HeapPtr>) -> Object {
        use baml_type::Name;
        use bex_vm_types::{Class, ClassMethodDef, ObjectIndex};

        let cleanup = finalizer.map(|function_ptr| ClassMethodDef {
            function: ObjectIndex::from_raw(0),
            function_ptr,
        });
        Object::Class(Box::new(Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Resource")),
            body: bex_vm_types::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            stream_done: false,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup,
            methods: Default::default(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        }))
    }

    fn class_field(name: &str, field_type: bex_vm_types::RuntimeTy) -> bex_vm_types::ClassField {
        bex_vm_types::ClassField {
            name: name.to_string(),
            field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
            field_type,
            description: None,
            alias: None,
            docstring: None,
            other: Default::default(),
            skip: false,
            stream_done: false,
            must_exist: false,
            runtime_type: None,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            json_omit_null: false,
            redact: false,
        }
    }

    fn finalizable_entries(heap: &BexHeap) -> Vec<HeapPtr> {
        let mut entries = heap.finalizable.lock().unwrap().instances.clone();
        entries.sort_unstable();
        entries.dedup();
        entries
    }

    #[test]
    fn finalizer_scan_visits_only_finalizable_instances() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let live = tlab.alloc_instance(class, vec![]);
        let dead = tlab.alloc_instance(class, vec![]);
        for i in 0..10_000_u32 {
            tlab.alloc_string(i.to_string());
        }
        assert_eq!(finalizable_entries(&heap), {
            let mut both = vec![live, dead];
            both.sort_unstable();
            both
        });

        FINALIZER_SCAN_VISITS.with(|visits| visits.set(0));
        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[live]) };

        assert_eq!(FINALIZER_SCAN_VISITS.with(std::cell::Cell::get), 2);
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(dead).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        let mut expected = vec![forwarding.get(live).unwrap(), forwarding.get(dead).unwrap()];
        expected.sort_unstable();
        assert_eq!(finalizable_entries(&heap), expected);
    }

    #[test]
    fn finalizable_instance_follows_collections_and_is_finalized_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let mut finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let mut instance = tlab.alloc_instance(class, vec![]);

        for _ in 0..2 {
            let (_, _, forwarding) = unsafe { heap.collect_garbage(&[instance]) };
            instance = forwarding.get(instance).unwrap();
            finalizer = forwarding.get(finalizer).unwrap();
            assert!(heap.take_pending_finalizers().is_empty());
            assert_eq!(finalizable_entries(&heap), vec![instance]);
        }

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let pending = heap.take_pending_finalizers();
        assert_eq!(
            pending,
            vec![(
                forwarding.get(instance).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        let finalized =
            unsafe { InstanceRef::of(pending[0].0) }.expect("a finalizer seed is an instance");
        assert!(finalized.begin_cleanup());

        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_pending_finalizers().is_empty());
        assert!(finalizable_entries(&heap).is_empty());
    }

    struct NoState;

    impl bex_vm_types::BexRustData for NoState {
        fn measure(&self, _: &mut bex_vm_types::Meter) {}
    }

    fn tagged_class_object(finalizer: Option<HeapPtr>) -> Object {
        let Object::Class(mut class) = class_object(finalizer) else {
            unreachable!("class_object builds a class")
        };
        class.body = bex_vm_types::ClassBody::RustType(baml_base::RustPayloadKind::Foreign);
        class.declared_crossing = baml_type::ClassCrossing::Opaque;
        Object::Class(class)
    }

    fn rust_instance(class: HeapPtr) -> Object {
        Object::RustInstance(bex_vm_types::RustInstance::new(
            class,
            bex_vm_types::ThinVec::new(),
            bex_vm_types::RustPayload::Foreign(Arc::new(NoState)),
        ))
    }

    #[test]
    fn rust_instance_is_finalized_once() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(tagged_class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let instance = tlab.alloc(rust_instance(class));
        assert_eq!(finalizable_entries(&heap), vec![instance]);

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let pending = heap.take_pending_finalizers();
        assert_eq!(
            pending,
            vec![(
                forwarding.get(instance).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
        let Object::RustInstance(finalized) = (unsafe { pending[0].0.get() }) else {
            panic!("the finalizer seed is the `rust class` instance");
        };
        assert!(finalized.cleaned.begin());
        assert!(!finalized.cleaned.begin(), "the latch runs `cleanup` once");

        unsafe { heap.collect_garbage(&[]) };
        assert!(heap.take_pending_finalizers().is_empty());
        assert!(finalizable_entries(&heap).is_empty());
    }

    #[test]
    fn rebuilt_list_includes_rust_instances() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(tagged_class_object(None));
        let older = tlab.alloc(rust_instance(class));
        assert!(finalizable_entries(&heap).is_empty());

        unsafe {
            *class.get_mut() = tagged_class_object(Some(finalizer));
        }
        heap.invalidate_finalizable_instances();

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(older).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
    }

    #[test]
    fn class_that_gains_a_finalizer_rebuilds_the_list() {
        let heap = BexHeap::new(vec![]);
        let mut tlab = Tlab::new(Arc::clone(&heap));
        let finalizer = tlab.alloc_string("cleanup".to_string());
        let class = tlab.alloc(class_object(None));
        let older = tlab.alloc_instance(class, vec![]);
        assert!(finalizable_entries(&heap).is_empty());

        unsafe {
            *class.get_mut() = class_object(Some(finalizer));
        }
        heap.invalidate_finalizable_instances();

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        assert_eq!(
            heap.take_pending_finalizers(),
            vec![(
                forwarding.get(older).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
    }

    #[test]
    fn finalizer_seeds_come_back_in_from_space_order() {
        let heap = BexHeap::new(vec![]);
        let mut low = Tlab::new(Arc::clone(&heap));
        let mut high = Tlab::new(Arc::clone(&heap));
        let finalizer = low.alloc_string("cleanup".to_string());
        let class = low.alloc(class_object(Some(finalizer)));
        heap.note_finalizable_class();
        let plain = low.alloc(class_object(None));
        low.alloc_instance(plain, vec![]);
        let late = high.alloc_instance(class, vec![]);
        let early = low.alloc_instance(class, vec![]);
        assert!(early.cell() < late.cell());

        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        let order: Vec<HeapPtr> = heap
            .take_pending_finalizers()
            .into_iter()
            .map(|(instance, _)| instance)
            .collect();
        assert_eq!(
            order,
            vec![
                forwarding.get(early).unwrap(),
                forwarding.get(late).unwrap()
            ]
        );
    }
}

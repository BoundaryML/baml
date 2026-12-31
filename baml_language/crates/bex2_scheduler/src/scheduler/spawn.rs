//! Starting tasks.

use std::{
    ptr::NonNull,
    sync::{Arc, atomic::Ordering},
};

use bex2_abi::{
    OSWorker, RtPanic, TAG_OBJ_TYPE, instance_slots_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    FUTURE_CANCELLED, HostClosureObject, InstanceObject, Object, ObjectLayout, ThinPtr, TypeObject,
    Value,
};

use super::{
    BexScheduler,
    hooks::{CallableFutureTyFn, GLOBAL_CALLABLE_FUTURE_TY_FN},
    wait::StepNext,
};
#[cfg(stackless)]
use crate::stackless::on_thread_stack;
#[cfg(not(stackless))]
use crate::switch::on_thread_stack;
use crate::{
    future::value_as_future,
    handles::{extract_rust_handle_arc, extract_rust_handle_arcs, extract_type_ptr},
    os_thread::OsThreadHandle,
    sync::{CancelNode, CancelTokenInner, Need, SemaphoreInner},
    task::{ActiveWait, BexTask, BexTaskRef, RootCall, RunItem},
};

#[inline]
#[cfg(not(stackless))]
pub(super) fn capture_spawn_site(worker: &OSWorker) -> usize {
    let seg = worker.header.anchor_head.get();
    if seg.is_null() {
        0
    } else {
        // SAFETY: `worker` is anchored at this `Anchored` runtime call.
        unsafe { (*seg).anchor_pc.get() }
    }
}

#[inline]
#[cfg(stackless)]
pub(super) fn capture_spawn_site(worker: &OSWorker) -> usize {
    let top_fp = worker.ext.top_fp.get();
    let task = worker.ext.current_task.get().cast::<BexTask>();
    if top_fp != 0
        && !task.is_null()
        && top_fp < unsafe { (*task).boot_fp }
        && top_fp.is_multiple_of(bex2_heap::FRAME_ALIGN)
    {
        // SAFETY: `top_fp` points to the active compiled frame with a site ID at offset 0.
        unsafe { ((top_fp + bex2_heap::FRAME_SITE_OFFSET) as *const u32).read() as usize }
    } else {
        0
    }
}

/// What the `Plan` of a `spawn` can ask for. The default is a plain `spawn { ... }`.
#[derive(Default)]
pub(crate) struct SpawnOptions {
    name: Option<Arc<str>>,
    /// Not cancelled with the parent.
    is_root: bool,
    /// The task runs only there.
    os_thread: Option<Arc<OsThreadHandle>>,
    cancel_tokens: Vec<Arc<CancelTokenInner>>,
    /// The task starts once it holds a permit of each.
    semaphores: Vec<Arc<SemaphoreInner>>,
}

impl BexScheduler {
    /// Immediately settles a freshly allocated `FutureObject` as `FUTURE_CANCELLED`
    /// with null payload/context so unobserved cancelled spawns allocate zero panic
    /// objects, while `deliver_settled_future` materializes a fresh independent
    /// `Cancelled` exception for each awaiting task.
    pub(super) fn finish_pre_cancelled_future(&self, future_val: Value) -> Value {
        if let Some(fut) = value_as_future(future_val) {
            // SAFETY: Newly allocated `FutureObject` not yet published; exclusive settlement.
            unsafe {
                self.settle_and_wake(fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        future_val
    }

    /// Direct C-ABI `spawn { body }` executed on the caller's `BexTaskStack`
    /// (zero `SwitchFrame` context switch, zero `baml.spawn.Plan` allocation,
    /// zero heap `CancelToken` allocation!).
    ///
    /// # Safety
    /// Must be invoked from an anchored compiled BAML call site on `worker`.
    pub unsafe fn spawn_closure_direct(
        &self,
        worker: &mut OSWorker,
        entry_val: Value,
        future_ty_val: Value,
    ) -> Value {
        let mark = worker.root_mark();
        let r_entry = worker.push_root(entry_val);
        let future_ty_val = future_ty(worker, future_ty_val, entry_val);
        // SAFETY: Forwarded from this function's contract.
        let future = unsafe {
            self.spawn_child(
                worker,
                future_ty_val,
                SpawnOptions::default(),
                |worker, child| {
                    child.entry = worker.get_root(r_entry);
                },
            )
        };
        worker.pop_roots_to(mark);
        future
    }

    /// Spawns a zero-Rust-frame concurrent root call from any thread.
    ///
    /// Allocates a detached task (not a root task, no `FutureObject`, no parent
    /// cancellation link), records `embedder_data`, enqueues it on the scheduler,
    /// and wakes a worker. [`RootCall::prepare`] and [`RootCall::complete`] run
    /// on the worker's scheduler stack with zero Rust frames on `BexTaskStack`.
    pub fn spawn_root_call(
        self: &Arc<Self>,
        call: Box<dyn RootCall>,
        embedder_data: u64,
    ) -> BexTaskRef {
        #[cfg(not(stackless))]
        self.ensure_workers_started();
        let task = self.tasks.allocate();
        // SAFETY: `task` was exclusively allocated above and is not yet published.
        let task_ref = unsafe {
            (*task).root_call = Some(call);
            (*task).set_embedder_data(embedder_data);
            BexTaskRef::from_raw(task)
        };
        self.wake_run_item(RunItem::from_bex_task(task));
        task_ref
    }

    /// Starts a task that calls the trampoline `entry` with `args` and
    /// `type_args`, as `baml_rt_call_value_prepare` returns them, and returns
    /// its `FutureObject`.
    ///
    /// # Safety
    /// `entry` must be a [`bex2_abi::TrampolineFn`] that accepts `args` and
    /// `type_args`, and `worker` must be in `SAFEPOINT_RUNNING`.
    pub unsafe fn spawn_call(
        &self,
        worker: &mut OSWorker,
        entry: *const u8,
        args: &[Value],
        type_args: &[Value],
    ) -> Value {
        // SAFETY: Forwarded from this function's contract.
        unsafe { self.spawn_call_typed(worker, entry, args, type_args, Value::NULL) }
    }

    pub unsafe fn spawn_call_typed(
        &self,
        worker: &mut OSWorker,
        entry: *const u8,
        args: &[Value],
        type_args: &[Value],
        future_ty_val: Value,
    ) -> Value {
        let mark = worker.root_mark();
        for &arg in args.iter().chain(type_args) {
            worker.push_root(arg);
        }
        let (argc, ntypeargs) = (args.len(), type_args.len());
        // SAFETY: Forwarded from this function's contract.
        let future = unsafe {
            self.spawn_child(
                worker,
                future_ty_val,
                SpawnOptions::default(),
                |worker, child| {
                    child.boot_args = (0..argc).map(|i| worker.get_root(mark + i)).collect();
                    child.boot_type_args = (argc..argc + ntypeargs)
                        .map(|i| worker.get_root(mark + i))
                        .collect();
                    child.set_boot(entry as usize);
                },
            )
        };
        worker.pop_roots_to(mark);
        future
    }

    /// Allocates a child of the running task and its `FutureObject`, lets
    /// `install` set what it runs, and enqueues it.
    ///
    /// `future_ty_val` is the type of the future, if it is a type.
    ///
    /// `install` runs after the last allocation, so it must read heap values
    /// from roots and must not allocate.
    pub(crate) unsafe fn spawn_child(
        &self,
        worker: &mut OSWorker,
        future_ty_val: Value,
        options: SpawnOptions,
        install: impl FnOnce(&OSWorker, &mut BexTask),
    ) -> Value {
        let SpawnOptions {
            name,
            is_root,
            os_thread,
            cancel_tokens,
            semaphores,
        } = options;
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();
        let spawn_pc = if name.is_none() {
            capture_spawn_site(worker)
        } else {
            0
        };
        // `NB-29`: a task spawned inside a `defer` is not cancelled with its parent, so
        // that cleanup work is not cancelled before it starts.
        // SAFETY: `parent` is running this call, and slab tasks never move.
        let cancels_with_parent =
            !is_root && !parent.is_null() && unsafe { (*parent).shielded_depth == 0 };

        let mark = worker.root_mark();
        let r_ty = worker.push_root(future_ty_val);

        if (cancels_with_parent && unsafe { (*parent).is_cancelled() })
            || cancel_tokens.iter().any(|token| token.is_cancelled())
        {
            let ty = extract_type_ptr(worker.get_root(r_ty));
            worker.pop_roots_to(mark);
            let future_val = worker.alloc_future_val_typed(0, ty);
            return self.finish_pre_cancelled_future(future_val);
        }

        self.ensure_workers_started();

        let Some(child) = self.try_allocate_task_fast(slot) else {
            worker.pop_roots_to(mark);
            worker.throw_panic(RtPanic::AllocFailure("spawn failed: BexTaskSlab exhausted"));
            return Value::NULL;
        };
        // SAFETY: `child` was exclusively allocated above.
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        let mut cancel_wakes = Vec::new();
        // SAFETY: both tasks are live, and slab tasks never move.
        unsafe {
            let child_node = &raw mut (*child).cancel;
            if cancels_with_parent {
                CancelNode::link_child(
                    &raw mut (*parent).cancel,
                    child_node,
                    (*child).slab_index as usize,
                    &mut cancel_wakes,
                );
            }
            for token in &cancel_tokens {
                CancelNode::attach_ext_token(child_node, child_gen, token, &mut cancel_wakes);
            }
        }
        self.wake_tasks(cancel_wakes);

        let ty = extract_type_ptr(worker.get_root(r_ty));
        let future_val = worker.alloc_future_val_typed(child_handle, ty);
        worker.pop_roots_to(mark);

        // SAFETY: `child` is not yet enqueued, exclusive access.
        let child_ref = unsafe { &mut *child };
        child_ref.future = future_val;
        child_ref.spawn_name = name;
        child_ref.spawn_pc = spawn_pc;
        child_ref.os_thread = os_thread;
        unsafe { child_ref.inherit_embedder_data(parent) };
        install(worker, child_ref);
        if !parent.is_null() && unsafe { (*parent).in_finalizer_scope } {
            child_ref.in_finalizer_scope = true;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_task_spawn;
            if let Some(f) = hook {
                f(parent, child);
            }
        }

        if child_ref.is_cancelled() {
            let r_fut = worker.push_root(future_val);
            self.cancel_unstarted_task(slot, worker, child);
            let live_fut = worker.get_root(r_fut);
            worker.pop_roots_to(mark);
            return live_fut;
        }

        if !semaphores.is_empty() {
            let needs = Need::slots(semaphores);
            let ticket = self.admissions.request(needs, child, child_gen);
            child_ref.admission = Some(Arc::clone(&ticket));
            if !ticket.is_granted() {
                child_ref.active_wait = ActiveWait::Admission { ticket };
                if let StepNext::YieldToScheduler = self.drive_wait(slot, worker, child) {
                    return future_val;
                }
            }
        }
        self.wake_run_item(RunItem::from_bex_task(child));
        future_val
    }

    /// Direct C-ABI `Plan`-bearing `spawn` executed on the caller's `BexTaskStack`
    /// (zero `SwitchFrame` context switch!).
    ///
    /// # Safety
    /// Must be invoked from an anchored compiled BAML call site on `worker`.
    pub unsafe fn spawn_plan_direct(
        &self,
        worker: &mut OSWorker,
        plan_val: Value,
        packed_slots: u64,
    ) -> Value {
        if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
            worker.throw_panic(RtPanic::UserPanic("spawn: invalid Plan object"));
            return Value::NULL;
        }

        // Six 10-bit slot indices packed into 60 bits of `u64`:
        // [body, semaphores, cancel_tokens, root, os_thread, name].
        // SAFETY: `plan` is an instance, and the compiler packed indices of its slots.
        let field = |plan: Value, index: u32| unsafe {
            let slot = (packed_slots >> (10 * index)) & 0x3FF;
            (*instance_slots_ptr(value_as_raw_ptr(plan)).add(slot as usize)).get_relaxed()
        };
        // Nothing allocates on the heap before these are read.
        let options = SpawnOptions {
            semaphores: extract_rust_handle_arcs(field(plan_val, 1)),
            cancel_tokens: extract_rust_handle_arcs(field(plan_val, 2)),
            is_root: field(plan_val, 3).as_boolean().unwrap_or(false),
            os_thread: extract_rust_handle_arc(field(plan_val, 4)),
            // SAFETY: as above.
            name: unsafe { bex2_heap::read_string_str(field(plan_val, 5)) }.map(Arc::from),
        };

        let mark = worker.root_mark();
        let r_plan = worker.push_root(plan_val);
        let future_ty_val = future_ty(worker, plan_val, field(plan_val, 0));
        // SAFETY: Forwarded from this function's contract.
        let future = unsafe {
            self.spawn_child(worker, future_ty_val, options, |worker, child| {
                child.entry = field(worker.get_root(r_plan), 0);
            })
        };
        worker.pop_roots_to(mark);
        future
    }
}

/// The type of the future of a task that runs `callable`: `declared` if that is a type,
/// `Future<T, E>` if it is a `Plan<T, E>`, and otherwise what `callable` returns and
/// throws. Null if that is unknown. May allocate.
fn future_ty(worker: &mut OSWorker, declared: Value, callable: Value) -> Value {
    if extract_type_ptr(declared).is_some() {
        return declared;
    }
    // A plan without types allocates nothing, so `callable` has not moved.
    plan_future_ty(worker, declared)
        .or_else(|| synthesize_future_ty_from_callable(worker, callable))
        .map_or(Value::NULL, |ty| {
            // SAFETY: `ty` is a live `TypeObject`.
            unsafe { Value::object(TAG_OBJ_TYPE, ty.cast::<Object>()) }
        })
}

/// Allocates `Future<T, E>` for a `Plan<T, E>`.
fn plan_future_ty(worker: &mut OSWorker, plan: Value) -> Option<ThinPtr<TypeObject>> {
    if unsafe { value_layout(plan) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let raw = value_as_raw_ptr(plan);
    let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
    if usize::from(unsafe { *inst.as_ref().type_args() }) < 2 {
        return None;
    }
    let slots = unsafe { instance_slots_ptr(raw) };
    let ok_ty = extract_type_ptr(unsafe { (*slots.add(0)).get_relaxed() })?;
    let err_ty = extract_type_ptr(unsafe { (*slots.add(1)).get_relaxed() })?;
    Some(alloc_future_ty(worker, ok_ty, err_ty))
}

/// Allocates `Future<ok, err>`. Copying, hashing and comparing types recurse, and
/// so does growing the table of all types, whatever `ok` and `err` are.
fn alloc_future_ty(
    worker: &mut OSWorker,
    ok: ThinPtr<TypeObject>,
    err: ThinPtr<TypeObject>,
) -> ThinPtr<TypeObject> {
    on_thread_stack(worker, |worker| worker.alloc_future_ty_from_parts(ok, err))
}

/// Resolves a `TypeObject(RealizedTy::Future(ret, throws))` from a callable
/// `Value`, preferring the `bex2_runtime` hook when registered and falling back
/// to direct `HostClosureObject` metadata otherwise.
fn synthesize_future_ty_from_callable(
    worker: &mut OSWorker,
    callable: Value,
) -> Option<ThinPtr<TypeObject>> {
    let mark = worker.root_mark();
    let r_callable = worker.push_root(callable);
    let raw_fn = GLOBAL_CALLABLE_FUTURE_TY_FN.load(Ordering::Acquire);
    if !raw_fn.is_null() {
        // SAFETY: Stored by `register_callable_future_ty_fn` with exact `CallableFutureTyFn` type.
        let hook: CallableFutureTyFn = unsafe { std::mem::transmute(raw_fn) };
        let callable = worker.get_root(r_callable);
        if let Some(ty) = on_thread_stack(worker, |worker| hook(worker, callable)) {
            worker.pop_roots_to(mark);
            return Some(ty);
        }
    }
    let callable = worker.get_root(r_callable);
    worker.pop_roots_to(mark);
    if unsafe { value_layout(callable) } == Some(ObjectLayout::HostClosure) {
        let raw = value_as_raw_ptr(callable);
        let hc =
            unsafe { ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        let hc_ref = unsafe { hc.as_ref() };
        let ok_ty = *hc_ref.return_ty();
        let err_ty = *hc_ref.throws_ty();
        return Some(alloc_future_ty(worker, ok_ty, err_ty));
    }
    None
}

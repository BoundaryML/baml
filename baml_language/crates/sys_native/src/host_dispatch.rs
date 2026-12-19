use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU32, Ordering},
    },
};

use once_cell::sync::{Lazy, OnceCell};
use sys_types::{BexExternalValue, CallId, CompletionHandle, OpError, SysOp, VmInternalError};

pub type HostDispatchFn =
    extern "C" fn(host_value_key: u64, call_id: u32, args: *const u8, length: usize);

static HOST_DISPATCH_FN: OnceCell<HostDispatchFn> = OnceCell::new();

pub type HostDispatchV2 = extern "C" fn(request: *const u8, length: usize);
pub type HostCancelFn = extern "C" fn(callback_id: u32);
static HOST_DISPATCH_V2: OnceCell<HostDispatchV2> = OnceCell::new();
static HOST_CANCEL_FN: OnceCell<HostCancelFn> = OnceCell::new();
pub fn set_dispatch_v2(callback: HostDispatchV2) {
    let _ = HOST_DISPATCH_V2.set(callback);
}
pub fn set_cancel_fn(callback: HostCancelFn) {
    let _ = HOST_CANCEL_FN.set(callback);
}
pub fn fire_dispatch_v2(request: &[u8]) -> bool {
    match HOST_DISPATCH_V2.get() {
        Some(callback) => {
            callback(request.as_ptr(), request.len());
            true
        }
        None => false,
    }
}

pub fn set_dispatch_fn(f: HostDispatchFn) {
    let _ = HOST_DISPATCH_FN.set(f);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostExecutionPhase {
    Queued,
    Running,
    Exited,
}

struct InflightCall {
    completion: Option<CompletionHandle>,
    origin: CallId,
    on_cancel: Option<Box<dyn FnOnce() + Send + Sync>>,
    execution: Option<HostExecutionPhase>,
    abi_execution: bool,
    resources: Option<Box<dyn Send + Sync>>,
    capture: Option<Arc<dyn sys_types::BexRustData>>,
}

static TABLE: Lazy<RwLock<HashMap<u32, InflightCall>>> = Lazy::new(|| RwLock::new(HashMap::new()));

static NEXT_CALL_ID: AtomicU32 = AtomicU32::new(1);

pub fn next_call_id() -> u32 {
    allocate_candidate(&NEXT_CALL_ID)
}

fn allocate_candidate(counter: &AtomicU32) -> u32 {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            Some(id.wrapping_add(1).max(1))
        })
        .expect("candidate update always succeeds")
}

#[must_use]
pub fn insert(call_id: u32, completion: CompletionHandle) -> bool {
    insert_for_call(call_id, CallId(0), completion)
}

#[must_use]
pub fn insert_for_call(call_id: u32, origin: CallId, completion: CompletionHandle) -> bool {
    insert_with_resources(call_id, origin, completion, Box::new(()))
}

#[must_use]
pub fn insert_with_resources(
    call_id: u32,
    origin: CallId,
    completion: CompletionHandle,
    resources: Box<dyn Send + Sync>,
) -> bool {
    insert_with_capture(call_id, origin, completion, resources, None)
}

#[must_use]
pub fn insert_with_capture(
    call_id: u32,
    origin: CallId,
    completion: CompletionHandle,
    resources: Box<dyn Send + Sync>,
    capture: Option<Arc<dyn sys_types::BexRustData>>,
) -> bool {
    let mut table = TABLE.write().unwrap();
    let collision = call_id == 0 || table.contains_key(&call_id);
    if collision {
        drop(table);
        tracing::error!(
            "host-call id {call_id} collided with a live in-flight entry; \
             refusing to overwrite and failing the new call"
        );
        completion.complete(Err(OpError::new(
            SysOp::BamlHostCallHostValue,
            VmInternalError::BridgeFailure {
                message: format!("host-call id {call_id} collided with a live in-flight call"),
            },
        )));
        return false;
    }
    table.insert(
        call_id,
        InflightCall {
            completion: Some(completion),
            origin,
            on_cancel: None,
            execution: None,
            abi_execution: false,
            resources: Some(resources),
            capture,
        },
    );
    true
}

pub fn execution_capture(call_id: u32) -> Option<Arc<dyn sys_types::BexRustData>> {
    TABLE.read().unwrap().get(&call_id)?.capture.clone()
}

pub fn origin_call_id(call_id: u32) -> Option<CallId> {
    TABLE
        .read()
        .unwrap()
        .get(&call_id)
        .filter(|call| call.completion.is_some())
        .map(|call| call.origin)
}

pub fn retain_execution(call_id: u32) -> Option<HostExecutionGuard> {
    let mut table = TABLE.write().unwrap();
    let call = table.get_mut(&call_id)?;
    if call.completion.is_none() || (call.execution.is_some() && !call.abi_execution) {
        return None;
    }
    call.execution = Some(HostExecutionPhase::Queued);
    call.abi_execution = false;
    Some(HostExecutionGuard(Some(call_id)))
}

pub fn retain_abi_execution(call_id: u32) {
    if let Some(call) = TABLE.write().unwrap().get_mut(&call_id) {
        call.execution = Some(HostExecutionPhase::Running);
        call.abi_execution = true;
    }
}

pub fn finish_abi_execution(call_id: u32) {
    let owned = TABLE
        .read()
        .unwrap()
        .get(&call_id)
        .is_some_and(|call| call.abi_execution);
    if owned {
        finish_execution(call_id);
    }
}

pub struct HostExecutionGuard(Option<u32>);

impl Drop for HostExecutionGuard {
    fn drop(&mut self) {
        if let Some(call_id) = self.0.take() {
            finish_execution(call_id);
        }
    }
}

pub fn start_execution(call_id: u32) -> Option<CallId> {
    let mut table = TABLE.write().unwrap();
    let call = table.get_mut(&call_id)?;
    if call.completion.is_none() || call.execution != Some(HostExecutionPhase::Queued) {
        return None;
    }
    call.execution = Some(HostExecutionPhase::Running);
    Some(call.origin)
}

pub fn execution_origin(call_id: u32) -> Option<CallId> {
    TABLE
        .read()
        .unwrap()
        .get(&call_id)
        .filter(|call| {
            matches!(
                call.execution,
                Some(HostExecutionPhase::Queued | HostExecutionPhase::Running)
            )
        })
        .map(|call| call.origin)
}

pub fn finish_execution(call_id: u32) -> bool {
    let (resources, hook, removed, abandoned) = {
        let mut table = TABLE.write().unwrap();
        let Some(call) = table.get_mut(&call_id) else {
            return false;
        };
        let Some(phase @ (HostExecutionPhase::Queued | HostExecutionPhase::Running)) =
            call.execution
        else {
            return false;
        };
        call.execution = Some(HostExecutionPhase::Exited);
        let abandoned = if phase == HostExecutionPhase::Queued {
            call.completion.take()
        } else {
            None
        };
        let resources = (call.resources.take(), call.capture.take());
        let hook = call.on_cancel.take();
        let removed = if call.completion.is_none() {
            table.remove(&call_id)
        } else {
            None
        };
        (resources, hook, removed, abandoned)
    };
    if let Some(completion) = abandoned {
        completion.complete(Err(OpError::new(
            SysOp::BamlHostCallHostValue,
            VmInternalError::BridgeFailure {
                message: "host callback was discarded before execution".into(),
            },
        )));
    }
    drop((resources, hook, removed));
    bex_external_types::host_release_dispatch::drain();
    true
}

pub fn set_cancellation_hook(call_id: u32, hook: impl FnOnce() + Send + Sync + 'static) -> bool {
    let mut hook: Option<Box<dyn FnOnce() + Send + Sync>> = Some(Box::new(hook));
    let installed = {
        let mut table = TABLE.write().unwrap();
        if let Some(call) = table
            .get_mut(&call_id)
            .filter(|call| call.completion.is_some())
        {
            std::mem::swap(&mut call.on_cancel, &mut hook);
            true
        } else {
            false
        }
    };
    drop(hook);
    installed
}

pub fn take(call_id: u32) -> Option<CompletionHandle> {
    let (completion, hook, removed) = {
        let mut table = TABLE.write().unwrap();
        let call = table.get_mut(&call_id)?;
        let completion = call.completion.take();
        let hook = call.on_cancel.take();
        let removed = if matches!(call.execution, None | Some(HostExecutionPhase::Exited)) {
            table.remove(&call_id)
        } else {
            None
        };
        (completion, hook, removed)
    };
    drop((hook, removed));
    completion
}

pub struct InflightGuard {
    call_id: u32,
}

impl InflightGuard {
    pub fn new(call_id: u32) -> Self {
        Self { call_id }
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        let (completion, hook, removed) = {
            let mut table = TABLE.write().unwrap();
            let Some(call) = table.get_mut(&self.call_id) else {
                return;
            };
            let completion = call.completion.take();
            let hook = if completion.is_some() {
                call.on_cancel.take()
            } else {
                None
            };
            let removed = if matches!(call.execution, None | Some(HostExecutionPhase::Exited)) {
                table.remove(&self.call_id)
            } else {
                None
            };
            (completion, hook, removed)
        };
        let cancelled = completion.is_some();
        drop((completion, removed));
        if cancelled {
            if let Some(callback) = HOST_CANCEL_FN.get() {
                callback(self.call_id);
            }
        }
        if let Some(on_cancel) = hook {
            on_cancel();
        }
    }
}

pub fn complete_with_value(call_id: u32, value: BexExternalValue) {
    if let Some(c) = take(call_id) {
        c.complete(Ok(value));
    } else {
        tracing::debug!("complete_host_call for unknown call id {call_id}");
    }
    finish_abi_execution(call_id);
}

pub fn complete_with_error(call_id: u32, err: OpError) {
    if let Some(c) = take(call_id) {
        c.complete(Err(err));
    } else {
        tracing::debug!("complete_host_call(error) for unknown call id {call_id}");
    }
    finish_abi_execution(call_id);
}

pub fn complete_with_outcome(call_id: u32, outcome: sys_types::HostOutcome) {
    if let Some(c) = take(call_id) {
        c.complete(Err(OpError::host_outcome(
            sys_types::SysOp::BamlHostCallHostValue,
            outcome,
        )));
    } else {
        tracing::debug!("complete_host_call(outcome) for unknown call id {call_id}");
    }
    finish_abi_execution(call_id);
}

pub fn complete_host_call_completion(call_id: u32, completion: sys_types::HostCallCompletion) {
    match OpError::from_completion(sys_types::SysOp::BamlHostCallHostValue, completion) {
        Ok(value) => complete_with_value(call_id, value),
        Err(error) => complete_with_error(call_id, error),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashSet, sync::Arc};

    use sys_types::{SysOp, SysOpResult};

    use super::*;

    #[test]
    fn candidate_ids_wrap_without_returning_zero_or_exhausting_allocator() {
        let counter = AtomicU32::new(u32::MAX);
        assert_eq!(allocate_candidate(&counter), u32::MAX);
        assert_eq!(allocate_candidate(&counter), 1);
        assert_eq!(allocate_candidate(&counter), 2);
    }

    fn contains(call_id: u32) -> bool {
        TABLE.read().unwrap().contains_key(&call_id)
    }

    struct ExitProbe(Arc<std::sync::atomic::AtomicUsize>);

    impl sys_types::BexRustData for ExitProbe {
        fn measure(&self, _: &mut sys_types::Meter) {}
    }

    impl Drop for ExitProbe {
        fn drop(&mut self) {
            let _ = TABLE.read().unwrap().len();
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn cancelled_waiter_retains_execution_resources_and_ancestry_until_actual_exit() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        let origin = CallId(123);
        let exits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        assert!(insert_with_resources(
            call_id,
            origin,
            completion,
            Box::new(ExitProbe(exits.clone()))
        ));
        let execution = retain_execution(call_id).unwrap();
        assert!(retain_execution(call_id).is_none());
        assert_eq!(start_execution(call_id), Some(origin));
        assert_eq!(start_execution(call_id), None);
        drop(InflightGuard::new(call_id));
        assert_eq!(origin_call_id(call_id), None);
        assert_eq!(execution_origin(call_id), Some(origin));
        assert_eq!(exits.load(Ordering::SeqCst), 0);
        complete_with_value(call_id, BexExternalValue::Int(7));
        assert!(take(call_id).is_none());
        assert_eq!(exits.load(Ordering::SeqCst), 0);
        drop(execution);
        assert_eq!(exits.load(Ordering::SeqCst), 1);
        assert_eq!(execution_origin(call_id), None);
        assert!(!finish_execution(call_id));
        assert!(!contains(call_id));
    }

    #[test]
    fn callback_owner_survives_retired_waiter_and_drops_outside_lock_at_exit() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        let exits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        assert!(insert_with_capture(
            call_id,
            CallId(123),
            completion,
            Box::new(()),
            Some(Arc::new(ExitProbe(exits.clone())))
        ));
        let execution = retain_execution(call_id).unwrap();
        assert!(start_execution(call_id).is_some());
        drop(InflightGuard::new(call_id));
        assert!(execution_capture(call_id).is_some());
        assert_eq!(exits.load(Ordering::SeqCst), 0);
        drop(execution);
        assert!(execution_capture(call_id).is_none());
        assert_eq!(exits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn dropping_queued_execution_fails_waiter_instead_of_stranding_it() {
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert(call_id, completion));
        let execution = retain_execution(call_id).unwrap();
        drop(execution);
        assert!(!contains(call_id));
        let SysOpResult::Async(result) = result else {
            panic!("expected pending waiter");
        };
        let error = result.await.expect_err("discard must resolve the waiter");
        assert!(matches!(
            error.payload,
            sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                VmInternalError::BridgeFailure { .. }
            ))
        ));
    }

    #[test]
    fn cancellation_before_host_start_disposes_queued_execution_without_running_it() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert(call_id, completion));
        let execution = retain_execution(call_id).unwrap();
        drop(InflightGuard::new(call_id));
        assert_eq!(start_execution(call_id), None);
        assert!(execution_origin(call_id).is_some());
        drop(execution);
        assert!(!contains(call_id));
    }

    #[test]
    fn result_delivery_and_actual_host_exit_can_happen_in_either_order() {
        for exit_first in [false, true] {
            let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
            let call_id = next_call_id();
            let exits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            assert!(insert_with_resources(
                call_id,
                CallId(1),
                completion,
                Box::new(ExitProbe(exits.clone()))
            ));
            let _execution = retain_execution(call_id).unwrap();
            assert!(start_execution(call_id).is_some());
            if exit_first {
                assert!(finish_execution(call_id));
                assert!(origin_call_id(call_id).is_some());
                assert!(execution_origin(call_id).is_none());
                assert!(retain_execution(call_id).is_none());
                assert!(!finish_execution(call_id));
            }
            complete_with_error(
                call_id,
                OpError::new(
                    SysOp::BamlHostCallHostValue,
                    VmInternalError::BridgeFailure {
                        message: "host error".into(),
                    },
                ),
            );
            drop(InflightGuard::new(call_id));
            if !exit_first {
                assert_eq!(exits.load(Ordering::SeqCst), 0);
                assert!(finish_execution(call_id));
            }
            assert_eq!(exits.load(Ordering::SeqCst), 1);
            assert!(!finish_execution(call_id));
            assert!(!contains(call_id));
        }
    }

    #[test]
    fn cancellation_racing_actual_exit_releases_execution_once() {
        for _ in 0..64 {
            let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
            let call_id = next_call_id();
            let exits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            assert!(insert_with_resources(
                call_id,
                CallId(1),
                completion,
                Box::new(ExitProbe(exits.clone()))
            ));
            let _execution = retain_execution(call_id).unwrap();
            assert!(start_execution(call_id).is_some());
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let other = barrier.clone();
            let worker = std::thread::spawn(move || {
                other.wait();
                drop(InflightGuard::new(call_id));
            });
            barrier.wait();
            assert!(finish_execution(call_id));
            worker.join().unwrap();
            assert_eq!(exits.load(Ordering::SeqCst), 1);
            assert!(!finish_execution(call_id));
            assert!(!contains(call_id));
        }
    }

    #[test]
    fn next_call_id_is_unique_and_nonzero() {
        let mut seen = HashSet::new();
        for _ in 0..1000 {
            let id = next_call_id();
            assert_ne!(id, 0, "minted call id must never be the reserved 0");
            assert!(seen.insert(id), "minted call id {id} was handed out twice");
        }
    }

    #[test]
    fn origin_is_scoped_to_one_dispatch_and_evicted_on_cancel() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        let origin = CallId(9876);
        assert!(insert_for_call(call_id, origin, completion));
        assert_eq!(origin_call_id(call_id), Some(origin));
        drop(InflightGuard::new(call_id));
        assert_eq!(origin_call_id(call_id), None);
    }

    #[test]
    fn cancellation_hook_runs_once_after_eviction_without_table_lock() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert_for_call(call_id, CallId(42), completion));
        let cancelled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = Arc::clone(&cancelled);
        assert!(set_cancellation_hook(call_id, move || {
            assert_eq!(origin_call_id(call_id), None);
            observed.fetch_add(1, Ordering::SeqCst);
        }));
        drop(InflightGuard::new(call_id));
        drop(InflightGuard::new(call_id));
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(!set_cancellation_hook(call_id, || panic!(
            "already evicted"
        )));
    }

    #[test]
    fn normal_completion_does_not_cancel_host_execution() {
        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert(call_id, completion));
        assert!(set_cancellation_hook(call_id, || panic!(
            "completed call cancelled"
        )));
        complete_with_value(call_id, BexExternalValue::Null);
        drop(InflightGuard::new(call_id));
        assert_eq!(origin_call_id(call_id), None);
    }

    #[test]
    fn completion_racing_cancellation_selects_one_terminal_owner() {
        for _ in 0..64 {
            let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
            let call_id = next_call_id();
            assert!(insert(call_id, completion));
            let cancelled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed = Arc::clone(&cancelled);
            assert!(set_cancellation_hook(call_id, move || {
                observed.fetch_add(1, Ordering::SeqCst);
            }));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let cancel_barrier = Arc::clone(&barrier);
            let worker = std::thread::spawn(move || {
                cancel_barrier.wait();
                drop(InflightGuard::new(call_id));
            });
            barrier.wait();
            let completed = take(call_id).is_some();
            worker.join().unwrap();
            assert_eq!(cancelled.load(Ordering::SeqCst), usize::from(!completed));
            assert_eq!(origin_call_id(call_id), None);
        }
    }

    #[test]
    fn guard_drop_evicts_in_flight_entry_on_cancel() {
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert(call_id, completion), "fresh id must insert cleanly");
        assert!(contains(call_id), "entry must be present after insert");

        let guard = InflightGuard::new(call_id);
        let fut = async move {
            let _guard = guard;
            result
        };
        drop(fut);

        assert!(
            !contains(call_id),
            "guard drop on cancel must evict the in-flight entry (no leak)"
        );
    }

    #[tokio::test]
    async fn guard_drop_after_normal_completion_is_noop() {
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(insert(call_id, completion), "fresh id must insert cleanly");
        let guard = InflightGuard::new(call_id);

        complete_with_value(call_id, BexExternalValue::Int(7));
        assert!(
            !contains(call_id),
            "completion must remove the in-flight entry"
        );

        let value = match result {
            SysOpResult::Async(fut) => fut.await.expect("expected Ok"),
            SysOpResult::Ready(Ok(v)) => v,
            SysOpResult::Ready(Err(e)) => panic!("unexpected error: {e}"),
        };
        assert!(matches!(
            value,
            sys_types::OpValue::External(BexExternalValue::Int(7))
        ));

        drop(guard);
        assert!(!contains(call_id));
    }

    #[test]
    fn fresh_id_insert_does_not_collide_with_live_entry() {
        let mut live = Vec::new();
        for _ in 0..64 {
            let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
            let id = next_call_id();
            assert!(insert(id, completion), "fresh id must insert cleanly");
            live.push(id);
        }

        let (_result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let fresh = next_call_id();
        assert!(
            !live.contains(&fresh),
            "freshly minted id collided with a live entry"
        );
        assert!(insert(fresh, completion), "fresh id must insert cleanly");

        for id in live {
            let _ = take(id);
        }
        let _ = take(fresh);
    }

    #[cfg(not(debug_assertions))]
    #[tokio::test]
    async fn collision_insert_returns_false_and_preserves_live_entry() {
        let (first_result, first_completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = next_call_id();
        assert!(
            insert(call_id, first_completion),
            "first insert must succeed"
        );

        let (second_result, second_completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        assert!(
            !insert(call_id, second_completion),
            "collision insert must return false"
        );

        complete_with_value(call_id, BexExternalValue::Int(1));
        let first = match first_result {
            SysOpResult::Async(fut) => fut.await.expect("first call resolves"),
            SysOpResult::Ready(Ok(v)) => v,
            SysOpResult::Ready(Err(e)) => panic!("unexpected error: {e}"),
        };
        assert!(matches!(first, BexExternalValue::Int(1)));

        let second_err = match second_result {
            SysOpResult::Async(fut) => fut.await.expect_err("second call must error"),
            SysOpResult::Ready(Ok(_)) => panic!("expected an error for the rejected call"),
            SysOpResult::Ready(Err(e)) => e,
        };
        assert!(matches!(
            second_err.payload,
            sys_types::OpErrorPayload::Vm(sys_types::VmRustFnError::InternalError(
                VmInternalError::BridgeFailure { message: _ }
            ))
        ));
    }
}

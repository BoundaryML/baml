use ::bex_heap::{
    HeapPermit, HeapPermitManager, InactiveHeapPermit, PermitProof, Tlab, TlabHolder,
};
use ::bex_vm_types::{
    FutureRead, HeapPtr, Object, ObjectType, RootHaver, RootVisitor, Value,
    errors::StackFrame,
    types::{FutureId, FutureInternalError, FutureType},
};
use ::core::sync::atomic::AtomicUsize;
use ::std::{collections::HashMap, sync::Arc};
use ::sys_types::CancellationToken;
use ::tokio::sync::{Mutex, MutexGuard, SetOnce};

use crate::EngineError;

pub(crate) type PendingJoinHandle = Arc<SetOnce<Result<(), FutureInternalError>>>;

#[derive(Debug, Clone)]
pub struct LeakedFuture {
    pub origin: Arc<str>,
    pub task: Option<crate::StuckTask>,
}

pub struct FutureManager {
    permit: Mutex<InactiveHeapPermit<FutureManagerInner>>,
}

impl FutureManager {
    pub fn new(permit: InactiveHeapPermit<FutureManagerInner>) -> Self {
        Self {
            permit: Mutex::new(permit),
        }
    }

    pub async fn acquire<'a>(&'a self, proof: PermitProof<'a>) -> FutureManagerGuard<'a> {
        FutureManagerGuard {
            permit_guard: self.permit.lock().await,
            proof,
        }
    }

    pub async fn active_future_count(&self, mgr: &HeapPermitManager) -> usize {
        let inactive = mgr.new_permit(()).await;
        let active = inactive.acquire().await;
        let guard = self.acquire(active.proof()).await;
        guard.active_future_count()
    }

    pub async fn pending_join_handles(&self, mgr: &HeapPermitManager) -> Vec<PendingJoinHandle> {
        let inactive = mgr.new_permit(()).await;
        let active = inactive.acquire().await;
        let mut guard = self.acquire(active.proof()).await;
        guard.pending_join_handles()
    }

    pub async fn cancel_pending_futures(
        &self,
        mgr: &HeapPermitManager,
        report: &crate::TaskReport,
    ) -> Vec<LeakedFuture> {
        let inactive = mgr.new_permit(()).await;
        let active = inactive.acquire().await;
        let mut guard = self.acquire(active.proof()).await;
        guard.cancel_pending_futures(report)
    }

    pub async fn force_settle_pending(&self, mgr: &HeapPermitManager) -> usize {
        let inactive = mgr.new_permit(()).await;
        let active = inactive.acquire().await;
        let mut guard = self.acquire(active.proof()).await;
        guard.force_settle_pending()
    }
}

pub struct FutureManagerGuard<'a> {
    permit_guard: MutexGuard<'a, InactiveHeapPermit<FutureManagerInner>>,
    proof: PermitProof<'a>,
}

impl FutureManagerGuard<'_> {
    pub fn active_future_count(&self) -> usize {
        self.holder().active_future_count()
    }

    pub fn new_future(
        &mut self,
        returns: bex_vm_types::RealizedTy,
        throws: bex_vm_types::RealizedTy,
        cancel: CancellationToken,
        origin: std::sync::Arc<str>,
    ) -> (FutureId, HeapPtr) {
        let inner = self.holder_mut();
        let id = inner
            .next_future_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = FutureId::from_usize(id);

        let work_guard = inner.bex_work.register_work();
        let ptr = inner
            .tlab
            .alloc_future(::bex_vm_types::Future::pending(id, returns, throws, cancel));

        inner
            .active_futures
            .insert(id, FutureWork::new(work_guard, ptr, origin));
        (id, ptr)
    }

    pub fn fulfill_future(&mut self, id: FutureId, value: Value) -> Result<(), EngineError> {
        if let Some(work) = self.take_pending(id)? {
            let fut = unsafe { work.future_ref() }?;
            let _ = unsafe { fut.settle_ready(value) };
        }
        Ok(())
    }

    pub fn err_future(
        &mut self,
        id: FutureId,
        err: Value,
        trace: Vec<StackFrame>,
    ) -> Result<(), EngineError> {
        if let Some(work) = self.take_pending(id)? {
            let fut = unsafe { work.future_ref() }?;
            let _ = unsafe { fut.settle_error(err, trace) };
        }
        Ok(())
    }

    pub fn cancel_future(&mut self, id: FutureId) -> Result<(), EngineError> {
        if let Some(work) = self.take_pending(id)? {
            let _ = unsafe { work.future_ref() }?.settle_cancelled();
        }
        Ok(())
    }

    pub fn mark_cancelled(&mut self, id: FutureId) -> Result<(), EngineError> {
        let Some(entry) = self.holder().active_futures.get(&id) else {
            return Ok(());
        };
        let future = unsafe { entry.future_ref() }?;
        future.mark_cancelled();
        Ok(())
    }

    pub fn internal_error_future(
        &mut self,
        id: FutureId,
        err: EngineError,
    ) -> Result<(), EngineError> {
        let entry = self
            .holder_mut()
            .active_futures
            .get_mut(&id)
            .ok_or(EngineError::FutureNotFound { future_id: id })?;
        let fut = unsafe { entry.future_ref() }?;
        let observed = FutureType::of(fut);
        if !matches!(fut.read(), FutureRead::Pending(_)) {
            entry.finish_work();
            debug_assert!(
                false,
                "internal_error_future called on non-Pending future {id:?} \
                 (actual: {observed:?}); invariant violated"
            );
            return Err(EngineError::TypeMismatch {
                message: format!(
                    "internal_error_future called on non-Pending future {id:?} \
                     (actual: {observed:?})"
                ),
            });
        }
        if !fut.settle_internal_error(Box::new(err)) {
            let actual = FutureType::of(fut);
            tracing::warn!(
                ?id,
                ?actual,
                "internal_error_future CAS lost to a concurrent terminal \
                 transition (likely f.cancel()); engine error discarded"
            );
        }
        entry.finish_work();
        Ok(())
    }

    pub fn settle_spawn_engine_error(&mut self, id: FutureId, err: EngineError) {
        let Some(entry) = self.holder_mut().active_futures.get_mut(&id) else {
            tracing::error!(
                ?id,
                ?err,
                "spawn thread terminated with an engine error but its future \
                 is not active; error dropped"
            );
            return;
        };
        let fut = match unsafe { entry.future_ref() } {
            Ok(fut) => fut,
            Err(handle_err) => {
                tracing::error!(
                    ?id,
                    ?err,
                    ?handle_err,
                    "spawn thread terminated with an engine error but its \
                     future handle is unreadable; error dropped"
                );
                return;
            }
        };
        let _ = fut.settle_internal_error(Box::new(err));
        entry.finish_work();
    }

    fn take_pending(&mut self, id: FutureId) -> Result<Option<FutureWork>, EngineError> {
        let already_settled = {
            let Some(entry_ref) = self.holder().active_futures.get(&id) else {
                return Ok(None);
            };
            let fut = unsafe { entry_ref.future_ref() }?;
            !matches!(fut.read(), FutureRead::Pending(_))
        };
        if already_settled {
            let _ = self.holder_mut().remove_future(id);
            return Ok(None);
        }
        let entry = self
            .holder_mut()
            .remove_future(id)
            .expect("entry was present in phase 1 and we hold the `FutureManager` Mutex");
        Ok(Some(entry))
    }
    pub fn future_ready(
        &mut self,
        id: FutureId,
    ) -> Result<impl Future<Output = Result<(), EngineError>> + use<>, EngineError> {
        let inner = self.holder();
        let waiter = match inner.active_futures.get(&id) {
            Some(entry) => {
                let fut = unsafe { entry.future_ref() }?;
                Some(fut.ready_waiter())
            }
            None => {
                let next = inner
                    .next_future_id
                    .load(std::sync::atomic::Ordering::Relaxed);
                if id.as_usize() >= next {
                    return Err(EngineError::FutureNotFound { future_id: id });
                }
                None
            }
        };
        Ok(async move {
            match waiter {
                Some(w) => match w.wait().await {
                    Ok(()) => Ok(()),
                    Err(boxed) => match boxed.downcast_ref::<EngineError>().cloned() {
                        Some(engine_err) => Err(engine_err),
                        None => Err(EngineError::Other(format!(
                            "future internal error (non-EngineError payload): {boxed}"
                        ))),
                    },
                },
                None => Ok(()),
            }
        })
    }

    pub(crate) fn cancel_pending_futures(
        &mut self,
        report: &crate::TaskReport,
    ) -> Vec<LeakedFuture> {
        self.holder()
            .active_futures
            .iter()
            .filter_map(|(id, state)| {
                let fut = unsafe { state.future_ref() }.ok()?;
                if !matches!(fut.read(), FutureRead::Pending(_)) {
                    return None;
                }
                fut.cancel.cancel();
                Some(LeakedFuture {
                    origin: std::sync::Arc::clone(&state.origin),
                    task: report.task_settling(*id).cloned(),
                })
            })
            .collect()
    }

    pub(crate) fn force_settle_pending(&mut self) -> usize {
        self.holder()
            .active_futures
            .values()
            .filter(|state| {
                let Ok(fut) = (unsafe { state.future_ref() }) else {
                    return false;
                };
                matches!(fut.read(), FutureRead::Pending(_)) && fut.settle_cancelled()
            })
            .count()
    }

    pub(crate) fn pending_join_handles(&mut self) -> Vec<PendingJoinHandle> {
        let settled: Vec<_> = self
            .holder()
            .active_futures
            .iter()
            .filter_map(|(id, state)| {
                let future = unsafe { state.future_ref() }.ok()?;
                (!matches!(future.read(), FutureRead::Pending(_))).then_some(*id)
            })
            .collect();
        for id in settled {
            self.holder_mut().remove_future(id);
        }
        self.holder()
            .active_futures
            .values()
            .filter_map(|state| {
                let fut = unsafe { state.future_ref() }.ok()?;
                matches!(fut.read(), FutureRead::Pending(_)).then(|| fut.ready_waiter())
            })
            .collect()
    }
}
impl TlabHolder for FutureManagerGuard<'_> {
    fn tlab(&self) -> &Tlab {
        self.holder().tlab()
    }
    fn tlab_mut(&mut self) -> &mut Tlab {
        self.holder_mut().tlab_mut()
    }
}
impl HeapPermit<FutureManagerInner> for FutureManagerGuard<'_> {
    fn holder(&self) -> &FutureManagerInner {
        unsafe { self.permit_guard.holder() }
    }
    fn holder_mut(&mut self) -> &mut FutureManagerInner {
        unsafe { self.permit_guard.holder_mut() }
    }
    fn proof(&self) -> PermitProof<'_> {
        self.proof
    }
}

pub struct FutureManagerInner {
    tlab: Tlab,
    next_future_id: AtomicUsize,
    active_futures: HashMap<FutureId, FutureWork>,
    bex_work: Arc<crate::bex_work::BexWork>,
}
impl FutureManagerInner {
    pub(crate) fn new(tlab: Tlab, bex_work: Arc<crate::bex_work::BexWork>) -> Self {
        Self {
            tlab,
            next_future_id: AtomicUsize::new(0),
            active_futures: HashMap::new(),
            bex_work,
        }
    }

    fn remove_future(&mut self, id: FutureId) -> Option<FutureWork> {
        let entry = self.active_futures.remove(&id)?;
        if entry.work_guard.is_none() {
            self.tlab.heap().notify_root_released();
        }
        Some(entry)
    }

    pub fn active_future_count(&self) -> usize {
        self.active_futures.len()
    }
}
impl FutureManagerInner {
    pub(crate) fn origins(&self) -> impl Iterator<Item = (FutureId, Arc<str>)> + '_ {
        self.active_futures
            .iter()
            .map(|(id, work)| (*id, Arc::clone(&work.origin)))
    }
}

impl RootHaver for FutureManagerInner {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            tlab: _,
            next_future_id: _,
            active_futures,
            bex_work: _,
        } = self;
        for work in active_futures.values_mut() {
            work.visit_roots(visitor);
        }
    }

    fn relocated(&mut self) {
        self.tlab.invalidate();
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}
impl TlabHolder for FutureManagerInner {
    fn tlab(&self) -> &Tlab {
        &self.tlab
    }
    fn tlab_mut(&mut self) -> &mut Tlab {
        &mut self.tlab
    }
}

struct FutureWork {
    work_guard: Option<crate::bex_work::BexWorkGuard>,
    future: HeapPtr,
    origin: std::sync::Arc<str>,
}
impl FutureWork {
    fn new(
        work_guard: crate::bex_work::BexWorkGuard,
        future: HeapPtr,
        origin: std::sync::Arc<str>,
    ) -> Self {
        Self {
            work_guard: Some(work_guard),
            future,
            origin,
        }
    }

    fn finish_work(&mut self) {
        drop(self.work_guard.take());
    }

    unsafe fn future_ref(&self) -> Result<&bex_vm_types::Future, EngineError> {
        let obj = unsafe { self.future.get() };
        match obj {
            Object::Future(fut) => Ok(fut),
            other => Err(EngineError::TypeMismatch {
                message: format!("Expected Future, got {:?}", ObjectType::of(other)),
            }),
        }
    }
}
impl RootHaver for FutureWork {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            work_guard: _,
            future,
            origin: _,
        } = self;
        future.visit_roots(visitor);
    }
}

#[cfg(test)]
mod tests {
    use ::bex_heap::{ActiveHeapPermit, BexHeap, HeapPermitManager};
    use ::bex_vm_types::Value;

    use super::*;

    async fn make_manager() -> (FutureManager, Arc<HeapPermitManager>) {
        let heap = BexHeap::new(Vec::new());
        let permit_manager = Arc::new(HeapPermitManager::new());
        let permit = permit_manager
            .new_permit(FutureManagerInner::new(
                Tlab::new_empty(Arc::clone(&heap)),
                crate::bex_work::BexWork::new(&heap),
            ))
            .await;
        (FutureManager::new(permit), permit_manager)
    }

    async fn temp_permit(pm: &HeapPermitManager) -> ActiveHeapPermit<()> {
        pm.new_permit(()).await.acquire().await
    }

    fn new_int_future(
        guard: &mut FutureManagerGuard<'_>,
        cancel: CancellationToken,
    ) -> (FutureId, HeapPtr) {
        guard.new_future(
            bex_vm_types::RealizedTy::int(),
            bex_vm_types::RealizedTy::never(),
            cancel,
            "test".into(),
        )
    }

    #[tokio::test]
    async fn fulfill_removes_entry() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _ptr) = new_int_future(&mut guard, CancellationToken::new());
        assert_eq!(guard.active_future_count(), 1);
        guard.fulfill_future(id, Value::int(42)).unwrap();
        assert_eq!(guard.active_future_count(), 0);
    }

    #[tokio::test]
    async fn pending_join_handles_includes_all_pending_futures() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        new_int_future(&mut guard, CancellationToken::new());
        new_int_future(&mut guard, CancellationToken::new());
        assert_eq!(guard.pending_join_handles().len(), 2);
    }

    #[tokio::test]
    async fn cancel_removes_entry_and_fires_token() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let token = CancellationToken::new();
        let (id, _ptr) = new_int_future(&mut guard, token.clone());
        assert!(!token.is_cancelled());
        guard.cancel_future(id).unwrap();
        assert_eq!(guard.active_future_count(), 0);
        assert!(token.is_cancelled());
    }

    #[tokio::test]
    async fn err_removes_entry_but_internal_error_leaks() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id_a, _) = new_int_future(&mut guard, CancellationToken::new());
        let (id_b, _) = new_int_future(&mut guard, CancellationToken::new());
        assert_eq!(guard.active_future_count(), 2);
        guard.err_future(id_a, Value::int(7), Vec::new()).unwrap();
        guard
            .internal_error_future(
                id_b,
                EngineError::TypeMismatch {
                    message: "boom".into(),
                },
            )
            .unwrap();
        assert_eq!(guard.active_future_count(), 1);
    }

    #[tokio::test]
    async fn internal_error_future_preserves_original_error_via_future_ready() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _) = new_int_future(&mut guard, CancellationToken::new());
        let original = EngineError::TypeMismatch {
            message: "synthetic op error".into(),
        };
        guard.internal_error_future(id, original.clone()).unwrap();
        assert_eq!(guard.active_future_count(), 1);

        let waiter = guard.future_ready(id).expect("waiter should be created");
        drop(guard);
        let surfaced = waiter.await.expect_err("InternalError should propagate");
        assert_eq!(surfaced, original);
    }

    #[tokio::test]
    async fn fulfill_after_internal_error_is_disallowed() {
        if cfg!(debug_assertions) {
            return;
        }
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _) = new_int_future(&mut guard, CancellationToken::new());
        let original = EngineError::TypeMismatch {
            message: "stale".into(),
        };
        guard.internal_error_future(id, original.clone()).unwrap();
        assert_eq!(guard.active_future_count(), 1);

        let result = guard.fulfill_future(id, Value::int(0));
        assert!(
            matches!(result, Err(EngineError::TypeMismatch { .. })),
            "fulfill_future after internal_error should reject in release; got {result:?}"
        );
        assert_eq!(
            guard.active_future_count(),
            1,
            "leaked InternalError entry must survive a rejected fulfill"
        );

        let waiter = guard.future_ready(id).expect("waiter should be created");
        drop(guard);
        let surfaced = waiter.await.expect_err("InternalError should propagate");
        assert_eq!(surfaced, original);
    }

    #[tokio::test]
    async fn double_complete_is_idempotent() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _) = new_int_future(&mut guard, CancellationToken::new());
        guard.fulfill_future(id, Value::int(1)).unwrap();
        let again = guard.fulfill_future(id, Value::int(2));
        assert!(again.is_ok(), "second fulfill should be idempotent no-op");
    }

    #[tokio::test]
    async fn future_ready_immediate_for_completed_id() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _) = new_int_future(&mut guard, CancellationToken::new());
        guard.fulfill_future(id, Value::int(1)).unwrap();
        let waiter = guard.future_ready(id).expect("expected immediate Ok");
        drop(guard);
        waiter.await.expect("should resolve to Ok(())");
    }

    #[tokio::test]
    async fn future_ready_for_never_issued_id_errors() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let bogus = FutureId::from_usize(usize::MAX);
        let result = guard.future_ready(bogus);
        assert!(matches!(result, Err(EngineError::FutureNotFound { .. })));
    }

    #[tokio::test]
    async fn future_ready_waiter_resolves_after_fulfill() {
        let (mgr, pm) = make_manager().await;
        let temp = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp.proof()).await;
        let (id, _) = new_int_future(&mut guard, CancellationToken::new());
        let waiter = guard.future_ready(id).expect("waiter should be created");
        drop(guard);

        let temp2 = temp_permit(&pm).await;
        let mut guard = mgr.acquire(temp2.proof()).await;
        guard.fulfill_future(id, Value::int(123)).unwrap();
        drop(guard);
        drop(temp2);

        waiter.await.expect("waiter should resolve to Ok(())");
        assert_eq!(mgr.active_future_count(&pm).await, 0);
    }
}

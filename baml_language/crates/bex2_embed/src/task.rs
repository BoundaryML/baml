use std::sync::Arc;

use bex2_heap_types::Value;
use bex2_scheduler::{
    BexTaskRef, CancelTokenInner, Scheduler, extract_rust_handle_arc, set_task_embedder_data,
    task_embedder_data,
};

use crate::{call::Engine, heap::Worker};

#[derive(Clone, Copy)]
pub struct CallHandle {
    engine_id: u64,
    task_ref: BexTaskRef,
}

// SAFETY: `BexTaskRef` points to a non-moving `BexTaskSlab` slot validated by
// its owning `engine_id` and monotonic `generation`.
unsafe impl Send for CallHandle {}
unsafe impl Sync for CallHandle {}

impl CallHandle {
    pub(crate) const fn from_task_ref(engine_id: u64, task_ref: BexTaskRef) -> Self {
        Self {
            engine_id,
            task_ref,
        }
    }

    pub fn cancel(&self, engine: &Engine) -> bool {
        if self.engine_id != engine.id() {
            return false;
        }
        // SAFETY: `self.engine_id == engine.id()` guarantees `self.task_ref` belongs
        // to `engine.scheduler()`, whose slab is alive for the duration of this call.
        unsafe { engine.scheduler().cancel_task_ref(self.task_ref) }
    }

    pub fn attach_token(&self, engine: &Engine, token: &CancelToken) -> bool {
        if self.engine_id != engine.id() {
            return false;
        }
        // SAFETY: `self.engine_id == engine.id()` guarantees `self.task_ref` belongs
        // to `engine.scheduler()`, whose slab is alive for the duration of this call.
        unsafe {
            engine
                .scheduler()
                .attach_cancel_token_to_task_ref(self.task_ref, &token.inner)
        }
    }
}

#[derive(Clone)]
pub struct CancelToken {
    inner: Arc<CancelTokenInner>,
}

impl CancelToken {
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
}

#[must_use]
pub fn cancel_token_of(v: Value) -> Option<CancelToken> {
    extract_rust_handle_arc::<CancelTokenInner>(v).map(|inner| CancelToken { inner })
}

impl Worker<'_> {
    #[must_use]
    pub fn embedder_word(&self) -> u64 {
        unsafe { task_embedder_data(self.raw()) }.unwrap_or(0)
    }

    pub fn set_embedder_word(&mut self, value: u64) -> bool {
        unsafe { set_task_embedder_data(self.raw(), value) }
    }

    #[must_use]
    pub fn is_cancellation(&self, v: Value) -> bool {
        Scheduler::from_worker(self.raw()).is_some_and(|s| s.is_cancelled_exception(v))
    }
}

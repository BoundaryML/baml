use std::sync::Arc;

use crate::{
    error::LspError,
    snapshot::{Snapshot, TaskFailure, run_guarded},
};

pub type Job = Box<dyn FnOnce() + Send + 'static>;

pub trait Executor: Send + Sync {
    fn spawn_job(&self, job: Job);
}

pub type ReadOutcome<R> = Result<Result<R, LspError>, TaskFailure>;

pub fn spawn_read<R: Send + 'static>(
    executor: &dyn Executor,
    snap: Snapshot,
    run: impl FnOnce(&Snapshot) -> Result<R, LspError> + Send + 'static,
    done: impl FnOnce(ReadOutcome<R>) + Send + 'static,
) {
    executor.spawn_job(Box::new(move || {
        let outcome = run_guarded(&snap, run);
        drop(snap);
        done(outcome);
    }));
}

pub struct ThreadPool {
    sender: crossbeam_channel::Sender<Job>,
}

impl ThreadPool {
    pub fn new(threads: usize) -> Self {
        let (sender, receiver) = crossbeam_channel::unbounded::<Job>();
        for index in 0..threads.max(1) {
            let receiver = receiver.clone();
            std::thread::Builder::new()
                .name(format!("baml-lsp-pool-{index}"))
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    }
                })
                .unwrap_or_else(|e| panic!("failed to spawn LSP pool thread: {e}"));
        }
        Self { sender }
    }

    pub fn default_size() -> usize {
        std::thread::available_parallelism()
            .map(std::num::NonZero::get)
            .unwrap_or(2)
            .clamp(2, 8)
    }
}

impl Executor for ThreadPool {
    fn spawn_job(&self, job: Job) {
        if self.sender.send(job).is_err() {
            tracing::warn!("LSP pool has shut down; dropping job");
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Inline;

impl Executor for Inline {
    fn spawn_job(&self, job: Job) {
        job();
    }
}

pub struct Executors {
    pub requests: Arc<dyn Executor>,
    pub diagnostics: Arc<dyn Executor>,
    pub io: Arc<dyn Executor>,
}

impl Executors {
    pub fn single(executor: Arc<dyn Executor>) -> Self {
        Self {
            requests: Arc::clone(&executor),
            diagnostics: Arc::clone(&executor),
            io: executor,
        }
    }

    pub fn inline() -> Self {
        Self::single(Arc::new(Inline))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn native_default() -> Self {
        Self {
            requests: Arc::new(ThreadPool::new(ThreadPool::default_size())),
            diagnostics: Arc::new(ThreadPool::new(1)),
            io: Arc::new(ThreadPool::new(2)),
        }
    }
}

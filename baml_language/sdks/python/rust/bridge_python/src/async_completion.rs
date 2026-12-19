use std::{
    collections::HashMap,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    panic::AssertUnwindSafe,
    sync::{Arc, LazyLock, Mutex, PoisonError, Weak},
};

use futures::FutureExt;
use pyo3::{
    PyTraverseError, PyVisit,
    exceptions::{PyException, PyRuntimeError},
    intern,
    prelude::*,
    sync::PyOnceLock,
};

use crate::{
    callback_dispatch::DispatchScope,
    runtime::{RetainedStream, execute_python_invocation, result_with_stream},
};

type Finished = (Py<PyAny>, bool, Vec<u8>, Option<RetainedStream>);

pub(crate) struct Queue {
    finished: Mutex<Vec<Finished>>,
    reader: UnixStream,
    writer: UnixStream,
}

impl Queue {
    fn push(&self, call: Finished) {
        let was_empty = {
            let mut finished = self.finished.lock().unwrap_or_else(PoisonError::into_inner);
            finished.push(call);
            finished.len() == 1
        };
        if was_empty {
            let _ = (&self.writer).write_all(&[1]);
        }
    }

    fn take(&self) -> Vec<Finished> {
        let mut wakeups = [0u8; 64];
        while matches!((&self.reader).read(&mut wakeups), Ok(n) if n > 0) {}
        std::mem::take(&mut *self.finished.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[pyclass(frozen)]
struct LoopQueue {
    queue: Arc<Queue>,
}

#[pymethods]
impl LoopQueue {
    fn __call__(&self, py: Python<'_>) -> PyResult<()> {
        let mut interrupted = None;
        for (future, stream, bytes, retained) in self.queue.take() {
            let future = future.bind(py);
            let resolved = std::panic::catch_unwind(AssertUnwindSafe(|| {
                resolve(future, stream, bytes, retained)
            }))
            .unwrap_or_else(|_| {
                fail(
                    future,
                    PyRuntimeError::new_err("BAML panicked while returning this call's result"),
                )
            });
            let Err(error) = resolved else {
                continue;
            };
            if error.is_instance_of::<PyException>(py) {
                error.write_unraisable(py, Some(future));
            } else if interrupted.is_none() {
                interrupted = Some(error);
            }
        }
        interrupted.map_or(Ok(()), Err)
    }

    fn __traverse__(&self, visit: PyVisit<'_>) -> Result<(), PyTraverseError> {
        let finished = self
            .queue
            .finished
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (future, ..) in finished.iter() {
            visit.call(future)?;
        }
        Ok(())
    }

    fn __clear__(&self) {
        let finished = std::mem::take(
            &mut *self
                .queue
                .finished
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        drop(finished);
    }
}

pub(crate) fn start(
    event_loop: &Bound<'_, PyAny>,
    queue: Arc<Queue>,
    request: Result<bridge_cffi::InvocationRequest, bridge_cffi::BridgeError>,
    stream: bool,
    environment: Option<DispatchScope>,
) -> PyResult<Py<PyAny>> {
    let py = event_loop.py();
    let future = event_loop.call_method0(intern!(py, "create_future"))?;
    if let Ok(request) = &request {
        let cancel = CancelOnCancelled {
            call_id: request.host_call_id(),
        };
        future.call_method1(intern!(py, "add_done_callback"), (cancel,))?;
    }
    let call = future.clone().unbind();
    match bridge_cffi::shared_tokio_runtime() {
        Ok(runtime) => {
            runtime.spawn(async move {
                let _environment = environment;
                let finished = AssertUnwindSafe(execute_python_invocation(request, stream))
                    .catch_unwind()
                    .await;
                let (bytes, retained) = finished.unwrap_or_else(|_| {
                    let panicked = bridge_cffi::BridgeError::Internal(
                        "BAML execution task panicked".to_owned(),
                    );
                    (bridge_cffi::error_to_outbound(panicked), None)
                });
                queue.push((call, stream, bytes, retained));
            });
        }
        Err(error) => queue.push((call, stream, bridge_cffi::error_to_outbound(error), None)),
    }
    Ok(future.unbind())
}

#[pyclass(frozen)]
struct CancelOnCancelled {
    call_id: u64,
}

#[pymethods]
impl CancelOnCancelled {
    fn __call__(&self, future: &Bound<'_, PyAny>) -> PyResult<()> {
        if future
            .call_method0(intern!(future.py(), "cancelled"))?
            .is_truthy()?
        {
            bridge_cffi::cancel_function_call_by_id(self.call_id);
        }
        Ok(())
    }
}

fn resolve(
    future: &Bound<'_, PyAny>,
    stream: bool,
    bytes: Vec<u8>,
    retained: Option<RetainedStream>,
) -> PyResult<()> {
    let py = future.py();
    if is_done(future)? {
        return Ok(());
    }
    let result = result_with_stream(py, bytes, retained, stream);
    if is_done(future)? {
        return Ok(());
    }
    match result {
        Ok(value) => future.call_method1(intern!(py, "set_result"), (value,))?,
        Err(error) => return fail(future, error),
    };
    Ok(())
}

fn fail(future: &Bound<'_, PyAny>, error: PyErr) -> PyResult<()> {
    let py = future.py();
    if !is_done(future)? {
        future.call_method1(intern!(py, "set_exception"), (error.into_value(py),))?;
    }
    Ok(())
}

fn is_done(future: &Bound<'_, PyAny>) -> PyResult<bool> {
    future
        .call_method0(intern!(future.py(), "done"))?
        .is_truthy()
}

type Registered = (Py<PyAny>, Option<Weak<Queue>>);

static LOOPS: LazyLock<Mutex<HashMap<usize, Registered>>> = LazyLock::new(Default::default);

pub(crate) fn running_loop_queue(
    py: Python<'_>,
) -> PyResult<Option<(Bound<'_, PyAny>, Arc<Queue>)>> {
    static GET_RUNNING_LOOP: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let event_loop = GET_RUNNING_LOOP
        .import(py, "asyncio", "get_running_loop")?
        .call0()?;
    let key = event_loop.as_ptr() as usize;
    let known = LOOPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .map(|(loop_ref, queue)| (loop_ref.clone_ref(py), queue.clone()));
    let queue = match known {
        Some((loop_ref, queue)) if loop_ref.bind(py).call0()?.is(&event_loop) => match queue {
            None => None,
            Some(queue) => match queue.upgrade() {
                Some(queue) => Some(queue),
                None => register(&event_loop),
            },
        },
        _ => register(&event_loop),
    };
    Ok(queue.map(|queue| (event_loop, queue)))
}

fn register(event_loop: &Bound<'_, PyAny>) -> Option<Arc<Queue>> {
    let py = event_loop.py();
    forget_closed_loops(py);

    static WEAKREF: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let loop_ref = WEAKREF
        .import(py, "weakref", "ref")
        .and_then(|weakref| weakref.call1((event_loop,)))
        .ok()?
        .unbind();
    let (reader, writer) = UnixStream::pair().ok()?;
    reader.set_nonblocking(true).ok()?;
    writer.set_nonblocking(true).ok()?;
    let fd = reader.as_raw_fd();
    let queue = Arc::new(Queue {
        finished: Mutex::new(Vec::new()),
        reader,
        writer,
    });
    let watched = watch(event_loop, fd, &queue).is_ok();
    let queue = watched.then_some(queue);

    let key = event_loop.as_ptr() as usize;
    let replaced = LOOPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, (loop_ref, queue.as_ref().map(Arc::downgrade)));
    drop(replaced);
    queue
}

fn watch(event_loop: &Bound<'_, PyAny>, fd: i32, queue: &Arc<Queue>) -> PyResult<()> {
    let py = event_loop.py();
    let callback = Py::new(
        py,
        LoopQueue {
            queue: Arc::clone(queue),
        },
    )?;
    static CONTEXT: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
    let context = CONTEXT.import(py, "contextvars", "Context")?.call0()?;
    let add_reader = event_loop.getattr(intern!(py, "add_reader"))?;
    context.call_method1(intern!(py, "run"), (add_reader, fd, callback))?;
    Ok(())
}

fn forget_closed_loops(py: Python<'_>) {
    let registered: Vec<(usize, Py<PyAny>, Option<Weak<Queue>>)> = LOOPS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(key, (loop_ref, queue))| (*key, loop_ref.clone_ref(py), queue.clone()))
        .collect();
    let closed: Vec<(usize, Py<PyAny>)> = registered
        .into_iter()
        .filter(|(_, loop_ref, queue)| {
            queue
                .as_ref()
                .is_some_and(|queue| queue.strong_count() == 0)
                || !is_open(loop_ref.bind(py))
        })
        .map(|(key, loop_ref, _)| (key, loop_ref))
        .collect();
    if closed.is_empty() {
        return;
    }
    let forgotten: Vec<Registered> = {
        let mut loops = LOOPS.lock().unwrap_or_else(PoisonError::into_inner);
        closed
            .iter()
            .filter_map(|(key, loop_ref)| {
                let same = loops.get(key).is_some_and(|(r, _)| r.is(loop_ref));
                same.then(|| loops.remove(key)).flatten()
            })
            .collect()
    };
    drop(forgotten);
}

fn is_open(loop_ref: &Bound<'_, PyAny>) -> bool {
    let py = loop_ref.py();
    let Ok(event_loop) = loop_ref.call0() else {
        return false;
    };
    !event_loop.is_none()
        && event_loop
            .call_method0(intern!(py, "is_closed"))
            .and_then(|closed| closed.is_truthy())
            .is_ok_and(|closed| !closed)
}

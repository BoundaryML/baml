//! An owned observation handle for an HTTP response that can outlive its caller.

use std::{ffi::c_void, ptr::NonNull, sync::Arc};

pub use bex2_heap_types::http_trace::HttpEvent;
use bex2_heap_types::http_trace::HttpRequest;

use crate::AsyncCx;

unsafe extern "C" {
    fn baml_native_rt_http_trace_open(worker: *mut c_void, request: *const c_void) -> *mut c_void;
    fn baml_native_rt_http_trace_event(trace: *mut c_void, event: *const c_void);
    fn baml_native_rt_http_trace_drop(trace: *mut c_void);
}

#[derive(Clone)]
pub struct HttpTrace(Arc<Handle>);

struct Handle(NonNull<c_void>);

// The runtime handle owns an Arc to a thread-safe observer and a numeric span
// ID. It holds no BAML values or mutator pointers.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { baml_native_rt_http_trace_drop(self.0.as_ptr()) };
    }
}

impl HttpTrace {
    pub fn open(
        _cx: &AsyncCx<'_>,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Option<Self> {
        let worker = crate::current_poll_ctx();
        if worker.is_null() {
            return None;
        }
        let request = HttpRequest {
            method,
            url,
            headers,
            body,
        };
        let trace =
            unsafe { baml_native_rt_http_trace_open(worker.cast(), (&raw const request).cast()) };
        NonNull::new(trace).map(|trace| Self(Arc::new(Handle(trace))))
    }

    pub fn event(&self, event: HttpEvent<'_>) {
        unsafe { baml_native_rt_http_trace_event(self.0.0.as_ptr(), (&raw const event).cast()) };
    }
}

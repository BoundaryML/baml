//! Where BAML program output goes.
//!
//! `eprintln` (and the resumable `baml_rt_eprintln_start`) write through
//! [`write_bytes`]. By default that is the process's stdout and stderr; an
//! embedder (the wasm module, which has no file descriptors) registers a writer
//! with [`set_output_writer`] instead. Native stdlib crates that print reach
//! the same writer through the exported `baml_rt_write_output`.

use std::{
    io::Write,
    sync::{
        RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// The stream a write targets.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    /// Standard output (`print`).
    Stdout = 1,
    /// Standard error (`eprint`, `eprintln`, rendered uncaught exceptions).
    Stderr = 2,
}

impl OutputStream {
    /// Decodes the C-ABI stream number (`1` stdout, `2` stderr).
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::Stdout),
            2 => Some(Self::Stderr),
            _ => None,
        }
    }
}

/// Receives program output: `stream` is `1` (stdout) or `2` (stderr), and
/// `ptr[0..len]` is UTF-8 text (not NUL-terminated).
pub type OutputWriterFn = unsafe extern "C" fn(stream: u32, ptr: *const u8, len: usize);

static WRITER: RwLock<Option<OutputWriterFn>> = RwLock::new(None);
static HAS_WRITER: AtomicBool = AtomicBool::new(false);

/// Registers `writer` for all program output, or restores the default
/// (process stdout/stderr) with `None`. Scheduler diagnostics follow: they go
/// to `writer`'s stderr stream while one is registered.
pub fn set_output_writer(writer: Option<OutputWriterFn>) {
    let mut slot = WRITER
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = writer;
    HAS_WRITER.store(writer.is_some(), Ordering::Release);
    drop(slot);
    bex2_scheduler::set_diagnostic_writer(writer.map(|_| write_diagnostic as fn(&str)));
}

fn write_diagnostic(line: &str) {
    write_line(OutputStream::Stderr, line.as_bytes());
}

/// Writes `bytes` to `stream`.
pub fn write_bytes(stream: OutputStream, bytes: &[u8]) {
    if HAS_WRITER.load(Ordering::Acquire) {
        let writer = *WRITER
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(w) = writer {
            // SAFETY: the registered writer accepts any byte range.
            unsafe { w(stream as u32, bytes.as_ptr(), bytes.len()) };
            return;
        }
    }
    match stream {
        OutputStream::Stdout => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(bytes);
            let _ = out.flush();
        }
        OutputStream::Stderr => {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(bytes);
        }
    }
}

/// Writes `bytes` followed by a newline to `stream`.
pub fn write_line(stream: OutputStream, bytes: &[u8]) {
    if HAS_WRITER.load(Ordering::Acquire) {
        let mut line = Vec::with_capacity(bytes.len() + 1);
        line.extend_from_slice(bytes);
        line.push(b'\n');
        write_bytes(stream, &line);
        return;
    }
    write_bytes(stream, bytes);
    write_bytes(stream, b"\n");
}

/// C entry point for native stdlib crates: writes `ptr[0..len]` to stream
/// `stream` (`1` stdout, `2` stderr) through the registered writer. Unknown
/// streams are ignored.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_write_output(stream: u32, ptr: *const u8, len: usize) {
    let Some(stream) = OutputStream::from_raw(stream) else {
        return;
    };
    let bytes = if len == 0 || ptr.is_null() {
        &[][..]
    } else {
        // SAFETY: caller guarantees `ptr[0..len]` is readable.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    write_bytes(stream, bytes);
}

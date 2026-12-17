//! Where BAML program output goes.
//!
//! `print`, `eprint` (`baml_rt_sys_write`), and `eprintln` (the resumable
//! `baml_rt_eprintln_start`) write through [`write_bytes`]. By default that is
//! a `write(2)` straight to file descriptor 1 or 2: on Linux a raw syscall,
//! with no libc and no `std::io` buffer in between. An embedder (the
//! wasm module, which has no file descriptors) registers a writer with
//! [`set_output_writer`] instead. Native stdlib crates that print reach the
//! same writer through the exported `baml_rt_write_output`.

use std::sync::{
    RwLock,
    atomic::{AtomicBool, Ordering},
};

use bex2_abi::{OSWorker, value_from_parts};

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
    // Errors are ignored: `print` has no error channel.
    let _ = write_fd(stream, bytes);
}

/// Writes all of `bytes` to the stream's file descriptor, retrying on `EINTR`
/// and short writes. Unbuffered, so nothing needs flushing.
#[cfg(unix)]
fn write_fd(stream: OutputStream, mut bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::{Mutex, PoisonError};

    use rustix::{io::Errno, stdio};

    // Held across the whole loop, like Go's per-fd write lock, so a write split
    // into several partial writes never interleaves with another thread's.
    static STDOUT: Mutex<()> = Mutex::new(());
    static STDERR: Mutex<()> = Mutex::new(());
    let (fd, lock) = match stream {
        OutputStream::Stdout => (stdio::stdout(), &STDOUT),
        OutputStream::Stderr => (stdio::stderr(), &STDERR),
    };
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    while !bytes.is_empty() {
        match rustix::io::write(fd, bytes) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(Errno::INTR) => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn write_fd(stream: OutputStream, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    match stream {
        OutputStream::Stdout => {
            let mut out = std::io::stdout().lock();
            out.write_all(bytes).and_then(|()| out.flush())
        }
        OutputStream::Stderr => std::io::stderr().lock().write_all(bytes),
    }
}

/// Writes `bytes` followed by a newline to `stream`, as one write so
/// concurrent lines do not interleave.
pub fn write_line(stream: OutputStream, bytes: &[u8]) {
    let mut line = Vec::with_capacity(bytes.len() + 1);
    line.extend_from_slice(bytes);
    line.push(b'\n');
    write_bytes(stream, &line);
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

/// `baml.io.print` / `baml.io.eprint`, which native code calls directly
/// instead of through the BEP-092 `std_io` glue (no argument marshalling,
/// spawned future, or scheduler round trip): writes string `s` to `stream`
/// (`1` stdout, `2` stderr). Unknown streams and non-string values write nothing.
///
/// The collector moves objects and frees dead strings' text, and it may run
/// while this worker is in native code, so the bytes are copied off the heap
/// before the (possibly blocking) write.
///
/// # Safety
/// `worker` must be the calling task's live worker, and `(s_hdr, s_pay)` a
/// live value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_sys_write(
    worker: *mut OSWorker,
    stream: u32,
    s_hdr: u64,
    s_pay: u64,
) {
    const INLINE: usize = 1024;
    let Some(stream) = OutputStream::from_raw(stream) else {
        return;
    };
    // SAFETY: the caller passes a live value; the slice is only read below,
    // before this worker leaves `RUNNING`.
    let Some(bytes) = (unsafe { crate::ops::read_string_bytes(value_from_parts(s_hdr, s_pay)) })
    else {
        return;
    };
    let mut inline = [0u8; INLINE];
    let spilled: Vec<u8>;
    let copy: &[u8] = if let Some(dst) = inline.get_mut(..bytes.len()) {
        dst.copy_from_slice(bytes);
        dst
    } else {
        spilled = bytes.to_vec();
        &spilled
    };
    // SAFETY: the caller passes its own live worker.
    let w = unsafe { &mut *worker };
    w.in_native(|| write_bytes(stream, copy));
}

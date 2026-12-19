use std::{
    io::Write,
    sync::{
        RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputStream {
    Stdout = 1,
    Stderr = 2,
}

impl OutputStream {
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            1 => Some(Self::Stdout),
            2 => Some(Self::Stderr),
            _ => None,
        }
    }
}

pub type OutputWriterFn = unsafe extern "C" fn(stream: u32, ptr: *const u8, len: usize);

static WRITER: RwLock<Option<OutputWriterFn>> = RwLock::new(None);
static HAS_WRITER: AtomicBool = AtomicBool::new(false);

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

pub fn write_bytes(stream: OutputStream, bytes: &[u8]) {
    if HAS_WRITER.load(Ordering::Acquire) {
        let writer = *WRITER
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(w) = writer {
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

#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_write_output(stream: u32, ptr: *const u8, len: usize) {
    let Some(stream) = OutputStream::from_raw(stream) else {
        return;
    };
    let bytes = if len == 0 || ptr.is_null() {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    write_bytes(stream, bytes);
}

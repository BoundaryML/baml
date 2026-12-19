#![allow(clippy::print_stderr)]

use std::sync::atomic::{AtomicBool, Ordering};

use bex_vm_types::bytecode::OpCode;

pub const DUMP_ENV: &str = "BAML_DEBUG_EXECUTED_OPCODES";

static SEEN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

#[inline]
pub(crate) fn record(op: u8) {
    let seen = &SEEN[usize::from(op)];
    if !seen.load(Ordering::Relaxed) {
        seen.store(true, Ordering::Relaxed);
        register_dump();
    }
}

pub fn executed() -> Vec<OpCode> {
    (0..=u8::MAX)
        .filter(|&byte| SEEN[usize::from(byte)].load(Ordering::Relaxed))
        .filter_map(|byte| OpCode::try_from(byte).ok())
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn register_dump() {
    use std::{fmt::Write as _, path::PathBuf, sync::OnceLock};

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn atexit(callback: extern "C" fn()) -> std::ffi::c_int;
    }

    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

    extern "C" fn write_executed() {
        let Some(Some(path)) = PATH.get() else {
            return;
        };
        let mut names = String::new();
        for op in executed() {
            let _ = writeln!(names, "{op:?}");
        }
        if let Err(error) = std::fs::write(path, names) {
            eprintln!(
                "could not write executed opcodes to {}: {error}",
                path.display()
            );
        }
    }

    PATH.get_or_init(|| {
        let path = match baml_env::path_var(DUMP_ENV) {
            Ok(path) => path?,
            Err(error) => {
                eprintln!("[opcode coverage] {error}; not written");
                return None;
            }
        };
        #[allow(unsafe_code)]
        unsafe {
            atexit(write_executed);
        }
        Some(path)
    });
}

#[cfg(target_arch = "wasm32")]
fn register_dump() {}

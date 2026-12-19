#![allow(clippy::print_stderr)]

use std::{
    cell::RefCell,
    fmt::Write as _,
    sync::{Mutex, OnceLock},
};

use rustc_hash::FxHashMap;

pub const MAX_LEN: usize = 4;
#[allow(clippy::cast_possible_truncation)]
const MAX_FILLED: u8 = MAX_LEN as u8;

const BATCH: usize = 1 << 16;

type Key = (u8, u32);

struct Registry {
    path: String,
    counts: Mutex<FxHashMap<Key, u64>>,
}

static REGISTRY: OnceLock<Option<Registry>> = OnceLock::new();

#[allow(unsafe_code)]
unsafe extern "C" {
    fn atexit(cb: extern "C" fn()) -> std::ffi::c_int;
}

struct Local {
    window: u32,
    filled: u8,
    pending: Vec<(u8, u32)>,
}

impl Drop for Local {
    fn drop(&mut self) {
        fold(&mut self.pending);
    }
}

thread_local! {
    static LOCAL: RefCell<Local> = const {
        RefCell::new(Local { window: 0, filled: 0, pending: Vec::new() })
    };
}

fn registry() -> Option<&'static Registry> {
    REGISTRY
        .get_or_init(|| {
            let path = match baml_env::path_var("DEV_BAML_VM_OP_MIX") {
                Ok(path) => path?,
                Err(error) => {
                    eprintln!("[op-mix] {error}; disabled");
                    return None;
                }
            };
            #[allow(unsafe_code)]
            unsafe {
                atexit(write_report);
            }
            Some(Registry {
                path: path.display().to_string(),
                counts: Mutex::new(FxHashMap::default()),
            })
        })
        .as_ref()
}

#[inline(never)]
pub fn record(op: u8) {
    if registry().is_none() {
        return;
    }
    LOCAL.with_borrow_mut(|local| {
        local.window = (local.window << 8) | u32::from(op);
        local.filled = (local.filled + 1).min(MAX_FILLED);
        local.pending.push((local.filled, local.window));
        if local.pending.len() >= BATCH {
            fold(&mut local.pending);
        }
    });
}

fn fold(pending: &mut Vec<(u8, u32)>) {
    let Some(registry) = registry() else {
        return;
    };
    let mut counts = registry
        .counts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (filled, window) in pending.drain(..) {
        for len in 1..=filled {
            let mask = if len as usize == MAX_LEN {
                u32::MAX
            } else {
                (1 << (8 * u32::from(len))) - 1
            };
            *counts.entry((len, window & mask)).or_default() += 1;
        }
    }
}

extern "C" fn write_report() {
    let Some(registry) = registry() else {
        return;
    };
    let _ = LOCAL.try_with(|local| fold(&mut local.borrow_mut().pending));
    let counts = registry
        .counts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rows: Vec<_> = counts.iter().collect();
    rows.sort_by(|a, b| b.1.cmp(a.1));
    let mut out = String::new();
    for (&(len, ops), n) in rows {
        let names: Vec<String> = (0..len)
            .rev()
            .map(|i| {
                let byte = ops.to_be_bytes()[3 - usize::from(i)];
                match bex_vm_types::bytecode::OpCode::try_from(byte) {
                    Ok(op) => format!("{op:?}"),
                    Err(_) => format!("op{byte}"),
                }
            })
            .collect();
        let _ = writeln!(out, "{n}\t{}", names.join(" "));
    }
    if let Err(error) = std::fs::write(&registry.path, out) {
        eprintln!("[op-mix] could not write {}: {error}", registry.path);
    }
}

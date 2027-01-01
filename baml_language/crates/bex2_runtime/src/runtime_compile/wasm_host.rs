//! What a scion's WebAssembly module needs of the host: slots in the function
//! table, safepoint site ids, and instantiation.

use std::{
    any::Any,
    sync::{Arc, Mutex},
};

use bex2_abi::{DescriptorError, ProgramDescriptor};

use super::{Event, PreparedScion, lock};
use crate::id_space::IdSpace;

#[link(wasm_import_module = "baml_host")]
unsafe extern "C" {
    /// Starts instantiating the relocatable scion `.wasm` module
    /// `bytes_ptr[..bytes_len]` against the runtime instance with the four
    /// immutable base globals; completes `op` (see `complete_foreign`).
    fn instantiate(
        op: u32,
        bytes_ptr: *const u8,
        bytes_len: usize,
        ro_base: u32,
        data_base: u32,
        table_base: u32,
        site_base: u32,
    );
    /// Grows the runtime's function table by `delta` null slots and
    /// returns the previous length, or -1.
    fn table_grow(delta: u32) -> i32;
}

/// The safepoint sites. An instance holds one program, and its own come first.
static SITES: Mutex<IdSpace> = Mutex::new(IdSpace::new(1));
/// The slots of the function table that were released. The host allocates the others.
static TABLE: Mutex<IdSpace> = Mutex::new(IdSpace::new(0));

/// Reads the program descriptor at `descriptor_addr` and records its site extent, so
/// that the sites of scions do not overlap it.
///
/// # Safety
///
/// `descriptor_addr` must be the address of the registered host program's descriptor.
pub unsafe fn enable_for_host(descriptor_addr: usize) -> Result<(), DescriptorError> {
    // SAFETY: the caller's contract.
    let desc = unsafe { ProgramDescriptor::read(descriptor_addr as *const u32) }?;
    lock(&SITES).next = desc.site_base.saturating_add(desc.site_count).max(1);
    Ok(())
}

/// The table slots and safepoint sites of a scion. They are released with the
/// package, which is when nothing can call its code any more.
#[derive(Default)]
struct Reservation {
    table: (u32, u32),
    sites: (u32, u32),
    /// The registered site table.
    words: Box<[u32]>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.words.is_empty() {
            bex2_heap::unregister_module_sites(self.sites.0, self.sites.1);
        }
        lock(&SITES).release(self.sites.0, self.sites.1);
        lock(&TABLE).release(self.table.0, self.table.1);
    }
}

/// Reserves table slots, and relocates and registers the scion's site table.
pub(super) fn reserve(
    table_len: u32,
    site_table: &[u8],
) -> Result<(u32, u32, Box<dyn Any + Send + Sync>), String> {
    let mut held = Reservation::default();
    if table_len != 0 {
        let reused = lock(&TABLE).reuse(table_len);
        let base = match reused {
            Some(base) => base,
            // SAFETY: host import.
            None => u32::try_from(unsafe { table_grow(table_len) })
                .map_err(|_| "the host could not grow the table".to_owned())?,
        };
        if base == 0 {
            return Err("host table_grow returned slot 0 (reserved null slot)".to_owned());
        }
        held.table = (base, table_len);
    }
    let table_base = held.table.0.max(1);
    if site_table.is_empty() {
        return Ok((table_base, 0, Box::new(held)));
    }

    let (words, rest) = site_table.as_chunks::<4>();
    let mut words: Box<[u32]> = words.iter().map(|&word| u32::from_le_bytes(word)).collect();
    let count = words.get(2).copied().unwrap_or(0);
    let needed = (count as usize).saturating_mul(3).saturating_add(3);
    let declared = words.get(1).copied().unwrap_or(0) as usize;
    if !rest.is_empty() || !(needed..=words.len()).contains(&declared) {
        return Err("malformed WASM scion site table".to_owned());
    }
    // Relocate each non-zero resume-thunk word from `(local_slot + 1)` to
    // `table_base + local_slot`.
    for site in words[3..needed].as_chunks_mut::<3>().0 {
        if site[1] != 0 {
            site[1] = (site[1].checked_add(table_base - 1))
                .ok_or("WASM scion site table thunk index overflow")?;
        }
    }
    let site_base = lock(&SITES).alloc(count).ok_or("site ids exhausted")?;
    held.sites = (site_base, count);
    // SAFETY: `held` keeps the words until it unregisters them.
    unsafe { bex2_heap::register_module_sites_raw_counted(site_base, words.as_ptr()) }
        .map_err(|e| e.to_string())?;
    held.words = words;
    Ok((table_base, site_base, Box::new(held)))
}

struct Pending {
    op: u32,
    prepared: PreparedScion,
    event: Arc<Event<Result<PreparedScion, String>>>,
}

/// Operation ids of instantiations the runtime starts. They are at or above
/// `0x8000_0000`, the range `baml_native_rt::host` routes to the foreign
/// completion handler.
const FOREIGN_OP_BASE: u32 = 0x8000_0000;

static PENDING: Mutex<(u32, Vec<Pending>)> = Mutex::new((FOREIGN_OP_BASE, Vec::new()));

/// Starts instantiating the module `wasm_bytes` of `prepared`.
pub(super) fn instantiate_scion(
    wasm_bytes: &[u8],
    prepared: PreparedScion,
    event: Arc<Event<Result<PreparedScion, String>>>,
) {
    #[expect(clippy::cast_possible_truncation, reason = "wasm32 addresses")]
    let (ro_base, data_base) = (prepared.ro_base as u32, prepared.data_base as u32);
    let (table_base, site_base) = (prepared.wasm_table_base, prepared.wasm_site_base);
    let op = {
        let (next, pending) = &mut *lock(&PENDING);
        let op = *next;
        *next = op.wrapping_add(1).max(FOREIGN_OP_BASE);
        pending.push(Pending {
            op,
            prepared,
            event,
        });
        op
    };
    // SAFETY: the host copies `wasm_bytes` synchronously before returning.
    unsafe {
        instantiate(
            op,
            wasm_bytes.as_ptr(),
            wasm_bytes.len(),
            ro_base,
            data_base,
            table_base,
            site_base,
        );
    }
}

/// The completion of an instantiation the runtime started.
///
/// `status == 1` (`End`) indicates `WebAssembly.instantiate` succeeded; any
/// other status carries a UTF-8 error message. Unknown ids are ignored.
///
/// # Safety
///
/// Caller must only pass `status == 1` after the dynamic WASM module has
/// finished instantiating its element segment into `__indirect_function_table`.
pub unsafe fn complete_foreign(op: u32, status: u32, data: &[u8]) {
    let done = {
        let pending = &mut lock(&PENDING).1;
        let Some(i) = pending.iter().position(|pending| pending.op == op) else {
            return;
        };
        pending.swap_remove(i)
    };
    done.event.set(match status {
        1 => Ok(done.prepared),
        _ => Err(String::from_utf8_lossy(data).into_owned()),
    });
}

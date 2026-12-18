//! `reflect.Package._compile` and `reflect.Package._finish`: compiling a
//! package at run time and loading it into the running program.
//!
//! The runtime does not contain the compiler: `bex2_*` crates do not depend
//! on `baml_*` crates. The compiler is installed through [`CompilerHooks`]
//! (on wasm, via the sidecar `compiler.wasm` module), and module instantiation
//! through [`ModuleHost`]. On wasm the default [`ModuleHost`] uses the
//! `baml_host.instantiate` and `baml_host.table_grow` imports. Without hooks
//! `_compile` throws `reflect.errors.CompilationError` with code
//! `E_RUNTIME_COMPILER_UNAVAILABLE`.
//!
//! The embedding must call [`set_host_descriptor`] after registering the
//! host program, so that reservations start past the host's ids and the
//! compiler finds the host image.

use std::{
    any::TypeId,
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{Arc, Mutex, PoisonError},
};

use bex2_abi::{
    OSWorker, ProgramDescriptor, ProgramInitFn, StaticLinkKeys, StaticRuntimeTables,
    rust_instance_to_value, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ObjectLayout, PackageObject, RustInstanceData, RustInstanceObject, RustPayloadVTable, ThinPtr,
    Value,
};

use crate::{
    dynamic::{DynamicModule, register_dynamic_program_with_publish},
    native_abi::{
        NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, baml_native_rt_async_start,
        baml_native_rt_set_async_fast_result, baml_native_rt_waker_clone,
        baml_native_rt_waker_drop, baml_native_rt_waker_wake,
    },
    ops::{array_get, array_len, map_keys, map_values, read_str},
    reflect::{
        arg_at,
        package::{alloc_package_val, read_package_ptr},
        program_of, throw_compilation_errors, throw_user_panic,
    },
};

// ============================================================================
// Host description and reservations
// ============================================================================

/// What the runtime knows about the host program, from its descriptor.
#[derive(Debug, Clone, Default)]
struct HostInfo {
    image: Option<&'static [u8]>,
}

/// Reusable id range allocator for one runtime identity space (`package`,
/// `type_def`, `global`, `site`, `type_index`). Reclaimed ranges from failed
/// compiles or uncommitted artifacts are coalesced and reused before advancing
/// `next`, and tail reclamations shrink `next` directly.
#[derive(Debug, Default)]
struct IdSpace {
    next: u32,
    /// Sorted, non-overlapping reclaimed `(base, len)` ranges with `len > 0`.
    free: Vec<(u32, u32)>,
}

impl IdSpace {
    const fn new() -> Self {
        Self {
            next: 0,
            free: Vec::new(),
        }
    }

    fn reset(&mut self, start: u32) {
        self.next = start;
        self.free.clear();
    }

    fn alloc(&mut self, count: u32) -> Option<u32> {
        if count == 0 {
            return Some(self.next);
        }
        if let Some(idx) = self.free.iter().position(|&(_, len)| len >= count) {
            let (base, len) = self.free[idx];
            if len == count {
                self.free.remove(idx);
            } else {
                self.free[idx] = (base + count, len - count);
            }
            return Some(base);
        }
        let base = self.next;
        self.next = base.checked_add(count)?;
        Some(base)
    }

    fn release(&mut self, base: u32, count: u32) {
        if count == 0 {
            return;
        }
        let Some(end) = base.checked_add(count) else {
            return;
        };
        let pos = self.free.partition_point(|&(b, _)| b < base);
        self.free.insert(pos, (base, count));
        // Coalesce with the next range if adjacent.
        if pos + 1 < self.free.len() {
            let (nb, nlen) = self.free[pos + 1];
            if end == nb {
                self.free[pos].1 += nlen;
                self.free.remove(pos + 1);
            }
        }
        // Coalesce with the previous range if adjacent.
        if pos > 0 {
            let (pb, plen) = self.free[pos - 1];
            let (cb, clen) = self.free[pos];
            if pb + plen == cb {
                self.free[pos - 1].1 = plen + clen;
                self.free.remove(pos);
            }
        }
        // Shrink `next` if the trailing free range reaches it.
        if let Some(&(lb, llen)) = self.free.last()
            && lb + llen == self.next
        {
            self.next = lb;
            self.free.pop();
        }
    }
}

/// Identity-space allocators for packages loaded at run time.
#[derive(Debug)]
struct Reservations {
    generation: u64,
    package: IdSpace,
    type_def: IdSpace,
    global: IdSpace,
    site: IdSpace,
    type_index: IdSpace,
}

impl Reservations {
    const fn new() -> Self {
        Self {
            generation: 0,
            package: IdSpace::new(),
            type_def: IdSpace::new(),
            global: IdSpace::new(),
            site: IdSpace::new(),
            type_index: IdSpace::new(),
        }
    }
}

/// Where a package loaded at run time placed its declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdPlacement {
    /// Runtime package id.
    pub package: u32,
    /// First runtime `TypeDefId` of the package's declarations.
    pub type_def_base: u32,
    /// First global slot of the package's globals.
    pub global_base: u32,
}

/// Where a module's data, table slots, sites, and static types go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModulePlacement {
    pub data_base: u32,
    /// Size in bytes reserved at `data_base` (0 if no host memory was reserved).
    pub data_size: u32,
    pub table_base: u32,
    pub site_base: u32,
    pub type_index_base: u32,
}

const MODULE_DATA_ALIGN: u32 = 16;

/// Owns a host-reserved linear memory block together with the exact
/// [`ModuleHost`] that reserved it. Dropping releases the block back to that
/// reserving host.
struct ReservedModuleData {
    host: Arc<dyn ModuleHost>,
    data_base: u32,
    data_size: u32,
}

impl ReservedModuleData {
    fn new(host: Arc<dyn ModuleHost>, data_base: u32, data_size: u32) -> Option<Self> {
        (data_size != 0).then_some(Self {
            host,
            data_base,
            data_size,
        })
    }
}

impl Drop for ReservedModuleData {
    fn drop(&mut self) {
        // SAFETY: `self.data_base` was returned by a live
        // `self.host.reserve_data(self.data_size, MODULE_DATA_ALIGN)` call and
        // `ReservedModuleData` holds sole ownership.
        unsafe {
            self.host
                .release_data(self.data_base, self.data_size, MODULE_DATA_ALIGN);
        }
    }
}

struct FreeTableRange {
    host: std::sync::Weak<dyn ModuleHost>,
    base: u32,
    len: u32,
}

/// Free function-table ranges reclaimed from modules that failed before
/// publication / `$init` execution. Keyed by a `Weak` reference to the
/// reserving host so expired hosts are discarded and a new host allocated at
/// the same address can never inherit stale table slots.
static FREE_TABLE_RANGES: Mutex<Vec<FreeTableRange>> = Mutex::new(Vec::new());

fn same_live_host(weak: &std::sync::Weak<dyn ModuleHost>, host: &Arc<dyn ModuleHost>) -> bool {
    weak.upgrade().is_some_and(|h| Arc::ptr_eq(&h, host))
}

fn alloc_free_table_range(host: &Arc<dyn ModuleHost>, len: u32) -> Option<u32> {
    let mut free = lock(&FREE_TABLE_RANGES);
    free.retain(|r| r.host.strong_count() > 0);
    let idx = free
        .iter()
        .position(|r| r.len >= len && same_live_host(&r.host, host))?;
    let base = free[idx].base;
    let avail = free[idx].len;
    if avail == len {
        free.swap_remove(idx);
    } else {
        free[idx].base = base + len;
        free[idx].len = avail - len;
    }
    Some(base)
}

fn return_free_table_range(host: &Arc<dyn ModuleHost>, base: u32, len: u32) {
    if len == 0 {
        return;
    }
    let mut free = lock(&FREE_TABLE_RANGES);
    free.retain(|r| r.host.strong_count() > 0);
    let mut start = base;
    let mut end = base.saturating_add(len);
    let mut i = 0;
    while i < free.len() {
        if same_live_host(&free[i].host, host) {
            let b = free[i].base;
            let l = free[i].len;
            let b_end = b.saturating_add(l);
            if b_end == start {
                start = b;
                free.swap_remove(i);
                continue;
            }
            if end == b {
                end = b_end;
                free.swap_remove(i);
                continue;
            }
        }
        i += 1;
    }
    free.push(FreeTableRange {
        host: Arc::downgrade(host),
        base: start,
        len: end - start,
    });
}

/// Owns a reserved function-table slot range on a specific [`ModuleHost`].
/// Dropping returns the range to [`FREE_TABLE_RANGES`] unless disarmed once the
/// module is published or enters `$init` (where callables may escape).
struct ReservedTableRange {
    host: Arc<dyn ModuleHost>,
    table_base: u32,
    table_len: u32,
    retained: bool,
}

impl ReservedTableRange {
    fn new(host: Arc<dyn ModuleHost>, table_base: u32, table_len: u32) -> Option<Self> {
        (table_len != 0).then_some(Self {
            host,
            table_base,
            table_len,
            retained: false,
        })
    }

    fn disarm(&mut self) {
        self.retained = true;
    }
}

impl Drop for ReservedTableRange {
    fn drop(&mut self) {
        if !self.retained {
            return_free_table_range(&self.host, self.table_base, self.table_len);
        }
    }
}

/// Owns reserved package/type-def/global identity ranges allocated during the
/// compiler's sizing pass. Dropping reclaims them unless disarmed on commit.
struct ReservedIdRange {
    generation: u64,
    package: u32,
    type_def_base: u32,
    type_defs: u32,
    global_base: u32,
    globals: u32,
    retained: bool,
}

impl ReservedIdRange {
    fn disarm(&mut self) {
        self.retained = true;
    }
}

impl Drop for ReservedIdRange {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        let mut r = lock(&RESERVED);
        if r.generation != self.generation {
            return;
        }
        r.package.release(self.package, 1);
        r.type_def.release(self.type_def_base, self.type_defs);
        r.global.release(self.global_base, self.globals);
    }
}

/// Owns reserved site-id and static-type-index ranges allocated during module
/// placement. Dropping reclaims them unless disarmed on commit.
struct ReservedModuleIdRange {
    generation: u64,
    site_base: u32,
    site_count: u32,
    type_index_base: u32,
    type_index_count: u32,
    retained: bool,
}

impl ReservedModuleIdRange {
    fn disarm(&mut self) {
        self.retained = true;
    }
}

impl Drop for ReservedModuleIdRange {
    fn drop(&mut self) {
        if self.retained {
            return;
        }
        let mut r = lock(&RESERVED);
        if r.generation != self.generation {
            return;
        }
        r.site.release(self.site_base, self.site_count);
        r.type_index
            .release(self.type_index_base, self.type_index_count);
    }
}

/// Owns all staged reservations (linear memory, function-table slots, and
/// runtime identity ranges) for a module before registration commits.
#[derive(Default)]
struct ReservedModulePlacement {
    ids: Option<ReservedIdRange>,
    module_ids: Option<ReservedModuleIdRange>,
    data: Option<ReservedModuleData>,
    table: Option<ReservedTableRange>,
}

impl ReservedModulePlacement {
    /// Permanently commits the reserved identity ranges once the module is
    /// published or enters `$init`.
    fn disarm_identities(&mut self) {
        if let Some(ids) = self.ids.as_mut() {
            ids.disarm();
        }
        if let Some(mids) = self.module_ids.as_mut() {
            mids.disarm();
        }
    }
}

/// Owns a registered module's safepoint entries and its reserved linear memory
/// block. Dropping always retires safepoint entries before freeing the module
/// data allocation they borrow from.
struct RetainedModuleResources {
    sites: Option<(u32, u32)>,
    _reserved_data: Option<ReservedModuleData>,
}

impl Drop for RetainedModuleResources {
    fn drop(&mut self) {
        if let Some((site_base, site_count)) = self.sites.take()
            && site_count != 0
        {
            bex2_heap::unregister_module_sites(site_base, site_count);
        }
        // `_reserved_data` drops after `Drop::drop` finishes, ensuring site
        // table pointers are never dereferenced after linear memory release.
    }
}

static HOST: Mutex<Option<HostInfo>> = Mutex::new(None);
static RESERVED: Mutex<Reservations> = Mutex::new(Reservations::new());
static PLACEMENTS: Mutex<Vec<IdPlacement>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records the host program's descriptor: its id extents (where
/// reservations start), its link keys (so dynamic modules bind to its
/// functions and rules), and its host image.
///
/// # Safety
///
/// For a version 2 descriptor, its link-key and host-image addresses must
/// point to static memory of the stated lengths in this address space. The
/// host program must be registered on `worker`'s runtime.
pub unsafe fn set_host_descriptor(worker: &OSWorker, desc: &ProgramDescriptor) {
    let keys: Option<StaticLinkKeys> = if desc.link_keys_len == 0 {
        None
    } else {
        // SAFETY: the caller's contract.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                desc.link_keys_addr as usize as *const u8,
                desc.link_keys_len as usize,
            )
        };
        borsh::from_slice(bytes).ok()
    };
    let image = (desc.host_image_len != 0).then(|| {
        // SAFETY: the caller's contract.
        unsafe {
            std::slice::from_raw_parts(
                desc.host_image_addr as usize as *const u8,
                desc.host_image_len as usize,
            )
        }
    });
    let program = program_of(worker);
    let packages = keys.as_ref().map_or_else(
        || program.map_or(0, |p| p.packages().len()),
        |k| k.packages.len(),
    );
    let types = program.map_or(0, |p| p.types().len());
    if let (Some(program), Some(keys)) = (program, keys) {
        program.dynamic_packages().set_host_link_keys(keys);
    }
    set_host_extents(
        image,
        u32::try_from(packages).unwrap_or(u32::MAX),
        desc.type_def_count,
        desc.global_count,
        desc.site_base + desc.site_count,
        u32::try_from(types)
            .unwrap_or(u32::MAX)
            .max(desc.type_index_count),
    );
}

/// Reads the version 2 descriptor at `descriptor_addr` (the value of the
/// host module's `BAML_PROGRAM` global) and records it with
/// [`set_host_descriptor`]. A version 1 descriptor records only the id
/// extents; `Package._compile` then throws `E_RUNTIME_COMPILER_UNAVAILABLE`.
///
/// # Errors
///
/// The descriptor's version is unknown.
///
/// # Safety
///
/// `descriptor_addr` must be the address of the registered host program's
/// descriptor, and that descriptor's addresses must be valid as for
/// [`set_host_descriptor`].
pub unsafe fn enable_for_host(
    worker: &OSWorker,
    descriptor_addr: usize,
) -> Result<(), bex2_abi::DescriptorError> {
    // SAFETY: the caller's contract.
    let desc = unsafe { ProgramDescriptor::read(descriptor_addr as *const u32) }?;
    // SAFETY: the caller's contract.
    unsafe { set_host_descriptor(worker, &desc) };
    Ok(())
}

/// Sets where reservations start and the host image, for an embedding that
/// does not have a version 2 descriptor (and for tests).
pub fn set_host_extents(
    image: Option<&'static [u8]>,
    packages: u32,
    type_defs: u32,
    globals: u32,
    site_end: u32,
    type_indices: u32,
) {
    *lock(&HOST) = Some(HostInfo { image });
    {
        let mut r = lock(&RESERVED);
        r.generation = r.generation.wrapping_add(1);
        r.package.reset(packages);
        r.type_def.reset(type_defs);
        r.global.reset(globals);
        r.site.reset(site_end.max(1));
        r.type_index.reset(type_indices);
    }
    lock(&PLACEMENTS).clear();
}

/// The placement of a package loaded at run time, by runtime id.
pub fn placement(package: u32) -> Option<IdPlacement> {
    lock(&PLACEMENTS)
        .iter()
        .copied()
        .find(|p| p.package == package)
}

// ============================================================================
// Hooks
// ============================================================================

/// A `Package` argument of `_compile`, by runtime package id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PackageArg {
    /// A package of the host program (its image index is its id).
    Host(u32),
    /// A package loaded at run time.
    Dynamic(u32),
}

/// What [`CompilerHooks::compile`] reserves through.
pub trait Reserve {
    /// Reserves a package id, `type_defs` type ids, and `globals` global
    /// slots for the new package.
    fn ids(&mut self, type_defs: u32, globals: u32) -> Result<IdPlacement, String>;
    /// The placement of an already loaded package.
    fn placement(&self, package: u32) -> Option<IdPlacement>;
    /// Reserves data, table slots, sites, and static type indices for the
    /// module about to be emitted.
    fn module(
        &mut self,
        data_len: u32,
        table_len: u32,
        site_count: u32,
        type_index_count: u32,
    ) -> Result<ModulePlacement, String>;
}

/// One `_compile` call.
pub struct CompileJob<'a> {
    /// The LZ4-compressed host image.
    pub host_image: &'a [u8],
    /// Source files, path to text.
    pub files: Vec<(String, String)>,
    /// The `packages` argument, alias to package.
    pub packages: Vec<(String, PackageArg)>,
    /// Every package loaded at run time: runtime id and compile surface.
    pub dynamic_packages: Vec<(u32, &'a [u8])>,
    pub reserve: &'a mut dyn Reserve,
}

/// A compiled module ready for `_finish`.
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// The wasm module bytes (or, for a native [`ModuleHost`], whatever it
    /// instantiates).
    pub bytes: Vec<u8>,
    /// The package's compile surface, attached to its `PackageObject`.
    pub surface: Vec<u8>,
    pub ids: IdPlacement,
    pub module: ModulePlacement,
}

/// Source range attached to a compiler diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileSpan {
    pub file: Option<String>,
    pub start: usize,
    pub end: usize,
}

/// One diagnostic of a failed compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileDiagnostic {
    pub code: String,
    pub message: String,
    pub severity: Option<String>,
    pub title: Option<String>,
    pub phase: Option<String>,
    pub primary_label: Option<String>,
    pub span: Option<CompileSpan>,
}

impl CompileDiagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            severity: None,
            title: None,
            phase: None,
            primary_label: None,
            span: None,
        }
    }
}

/// The compiler, installed by the embedding.
#[derive(Clone, Copy)]
pub struct CompilerHooks {
    pub compile: fn(CompileJob<'_>) -> Result<CompiledModule, Vec<CompileDiagnostic>>,
}

static COMPILER: Mutex<Option<CompilerHooks>> = Mutex::new(None);

/// Installs the compiler.
pub fn set_compiler_hooks(hooks: CompilerHooks) {
    *lock(&COMPILER) = Some(hooks);
}

/// A module the host has instantiated, as the runtime registers it.
pub struct InstantiatedModule {
    meta: &'static [u8],
    fn_ptrs: &'static [*const u8],
    tables: *const StaticRuntimeTables,
    keys: StaticLinkKeys,
    /// The module's package init function, if it has `$init` code.
    init: Option<ProgramInitFn>,
    /// The module's site table, if any, and its first site id.
    site_table: *const u32,
    site_base: u32,
    /// One past the last global slot the module uses.
    globals_end: u32,
}

impl InstantiatedModule {
    /// Constructs an instantiated module descriptor from raw pointers into a
    /// live instantiated module's static memory.
    ///
    /// # Errors
    ///
    /// Returns an error if `tables` is null.
    ///
    /// # Safety
    ///
    /// - `meta` and `fn_ptrs` must remain valid and immutable for as long as
    ///   the module stays registered in the runtime (until runtime teardown).
    /// - `tables` must be non-null, properly aligned, and point to a valid,
    ///   immutable [`StaticRuntimeTables`] for the module's registered lifetime.
    /// - If `site_table` is non-null, it must be 4-byte aligned and point to a
    ///   valid encoded site table whose declared words remain readable and
    ///   immutable until the site entries are retired.
    /// - If `init` is `Some`, it must be a valid entry point matching the
    ///   target's package-init calling convention.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn new(
        meta: &'static [u8],
        fn_ptrs: &'static [*const u8],
        tables: *const StaticRuntimeTables,
        keys: StaticLinkKeys,
        init: Option<ProgramInitFn>,
        site_table: *const u32,
        site_base: u32,
        globals_end: u32,
    ) -> Result<Self, String> {
        if tables.is_null() {
            return Err("instantiated module has no static tables".to_owned());
        }
        Ok(Self {
            meta,
            fn_ptrs,
            tables,
            keys,
            init,
            site_table,
            site_base,
            globals_end,
        })
    }
}

// SAFETY: the pointers refer to static module memory.
unsafe impl Send for InstantiatedModule {}

/// Completion of [`ModuleHost::instantiate`].
pub type InstantiateDone = Box<dyn FnOnce(Result<InstantiatedModule, String>) + Send>;

/// Instantiates compiled modules into the running program.
pub trait ModuleHost: Send + Sync {
    /// Reserves `len` bytes of linear memory aligned to `align` for a
    /// module's data and returns the address.
    fn reserve_data(&self, len: u32, align: u32) -> Result<u32, String>;
    /// Releases a data reservation made by [`Self::reserve_data`].
    ///
    /// # Safety
    ///
    /// `addr` must have been returned by a live `self.reserve_data(len, align)`
    /// call, must not be released more than once, and must not be accessed
    /// after this call returns.
    unsafe fn release_data(&self, _addr: u32, _len: u32, _align: u32) {}
    /// Grows the function table by `n` slots and returns the first new slot.
    fn grow_table(&self, n: u32) -> Result<u32, String>;
    /// Instantiates `module` against the runtime and calls `done`, now or
    /// later, with the registered module's description.
    fn instantiate(&self, module: &CompiledModule, done: InstantiateDone);
}

static MODULE_HOST: Mutex<Option<Arc<dyn ModuleHost>>> = Mutex::new(None);

/// Installs the module host (wasm installs `wasm_host::WasmModuleHost`
/// on first use).
pub fn set_module_host(host: Arc<dyn ModuleHost>) {
    *lock(&MODULE_HOST) = Some(host);
}

fn module_host() -> Option<Arc<dyn ModuleHost>> {
    let mut guard = lock(&MODULE_HOST);
    if guard.is_none() {
        *guard = host_platform::default_module_host();
    }
    guard.clone()
}

#[cfg(target_family = "wasm")]
mod host_platform {
    use std::sync::Arc;

    use super::{ModuleHost, wasm_host};

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn default_module_host() -> Option<Arc<dyn ModuleHost>> {
        Some(Arc::new(wasm_host::WasmModuleHost))
    }
}

#[cfg(not(target_family = "wasm"))]
mod host_platform {
    use std::sync::Arc;

    use super::ModuleHost;

    pub(super) const fn default_module_host() -> Option<Arc<dyn ModuleHost>> {
        None
    }
}

// ============================================================================
// Reservation through the module host
// ============================================================================

struct RuntimeReserve {
    host: Option<Arc<dyn ModuleHost>>,
    ids: Option<IdPlacement>,
    /// Reserved host data block & function-table range released automatically on
    /// Drop unless transferred into an [`Artifact`] via [`Self::take_reserved`].
    reserved: ReservedModulePlacement,
}

impl RuntimeReserve {
    fn take_reserved(&mut self) -> ReservedModulePlacement {
        std::mem::take(&mut self.reserved)
    }
}

impl Reserve for RuntimeReserve {
    fn ids(&mut self, type_defs: u32, globals: u32) -> Result<IdPlacement, String> {
        // Release any prior uncommitted `ids()` reservation from this compile
        // before reserving a fresh set.
        self.reserved.ids = None;
        let mut r = lock(&RESERVED);
        let generation = r.generation;
        let package = r.package.alloc(1).ok_or("package ids exhausted")?;
        let Some(type_def_base) = r.type_def.alloc(type_defs) else {
            r.package.release(package, 1);
            return Err("type ids exhausted".to_owned());
        };
        let Some(global_base) = r.global.alloc(globals) else {
            r.type_def.release(type_def_base, type_defs);
            r.package.release(package, 1);
            return Err("global slots exhausted".to_owned());
        };
        self.reserved.ids = Some(ReservedIdRange {
            generation,
            package,
            type_def_base,
            type_defs,
            global_base,
            globals,
            retained: false,
        });
        let placement = IdPlacement {
            package,
            type_def_base,
            global_base,
        };
        self.ids = Some(placement);
        Ok(placement)
    }

    fn placement(&self, package: u32) -> Option<IdPlacement> {
        placement(package)
    }

    fn module(
        &mut self,
        data_len: u32,
        table_len: u32,
        site_count: u32,
        type_index_count: u32,
    ) -> Result<ModulePlacement, String> {
        let host = self
            .host
            .as_ref()
            .ok_or("no module host is installed to load the package")?;
        // Release any prior uncommitted module-level reservation from this
        // compile before reserving a fresh one.
        self.reserved.data = None;
        self.reserved.table = None;
        self.reserved.module_ids = None;
        // Reserve host data & table slots before taking `RESERVED`, then
        // allocate `site` and `type_index` under the lock.
        let data_size = data_len.max(1);
        let data_base = host.reserve_data(data_size, MODULE_DATA_ALIGN)?;
        let reserved_data = ReservedModuleData::new(Arc::clone(host), data_base, data_size);
        let (table_base, reserved_table) = if table_len == 0 {
            (0, None)
        } else {
            let base = match alloc_free_table_range(host, table_len) {
                Some(reused) => reused,
                None => host.grow_table(table_len)?,
            };
            (
                base,
                ReservedTableRange::new(Arc::clone(host), base, table_len),
            )
        };
        let (generation, site_base, type_index_base) = {
            let mut r = lock(&RESERVED);
            let generation = r.generation;
            let site_base = r.site.alloc(site_count).ok_or("site ids exhausted")?;
            let Some(type_index_base) = r.type_index.alloc(type_index_count) else {
                r.site.release(site_base, site_count);
                return Err("type indices exhausted".to_owned());
            };
            (generation, site_base, type_index_base)
        };
        self.reserved.data = reserved_data;
        self.reserved.table = reserved_table;
        self.reserved.module_ids = Some(ReservedModuleIdRange {
            generation,
            site_base,
            site_count,
            type_index_base,
            type_index_count,
            retained: false,
        });
        Ok(ModulePlacement {
            data_base,
            data_size,
            table_base,
            site_base,
            type_index_base,
        })
    }
}

// ============================================================================
// CompileArtifact payload
// ============================================================================

/// The payload of a `reflect.CompileArtifact`: the module, the reserving host,
/// the reserved linear-memory data & function-table guards, and the packages it
/// was compiled against (pins), consumed by `_finish`.
struct Artifact {
    module: CompiledModule,
    /// The host that reserved `module.module` during `_compile`, retained so
    /// `_finish` instantiates against and releases on the same host even if
    /// `set_module_host` is called in between.
    host: Option<Arc<dyn ModuleHost>>,
    reserved: ReservedModulePlacement,
    pins: Vec<(String, PackageArg)>,
}

struct ArtifactVTable;

impl ArtifactVTable {
    unsafe extern "C" fn drop_box(ptr: *mut c_void) {
        if !ptr.is_null() {
            // SAFETY: created by `Box::into_raw` in `alloc_artifact`.
            unsafe { drop(Box::from_raw(ptr.cast::<Option<Artifact>>())) };
        }
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<Option<Artifact>>,
        drop_fn: Self::drop_box,
        clone_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };
}

fn alloc_artifact(w: &mut OSWorker, artifact: Artifact) -> Value {
    let cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "CompileArtifact"))
        .unwrap_or_else(|| w.runtime().anonymous_rust_class());
    let raw = Box::into_raw(Box::new(Some(artifact))).cast::<c_void>();
    let payload = unsafe { RustInstanceData::new(raw, Some(&ArtifactVTable::VTABLE)) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    unsafe { rust_instance_to_value(ri) }
}

fn take_artifact(val: Value) -> Option<Artifact> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    let ri = unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new(raw.cast())?) };
    let payload = unsafe { ri.as_ref().payload() };
    let vtable = payload.vtable()?;
    if (vtable.type_id)() != TypeId::of::<Option<Artifact>>() || payload.data().is_null() {
        return None;
    }
    unsafe { (*payload.data().cast::<Option<Artifact>>()).take() }
}

// ============================================================================
// Argument decoding
// ============================================================================

fn package_arg(w: &OSWorker, pkg: ThinPtr<PackageObject>) -> Option<PackageArg> {
    let program = program_of(w)?;
    if let Some(i) = program.packages().iter().position(|p| *p == pkg) {
        return Some(PackageArg::Host(u32::try_from(i).ok()?));
    }
    program
        .dynamic_packages()
        .loaded_packages()
        .iter()
        .find(|(_, p)| *p == pkg)
        .map(|(id, _)| PackageArg::Dynamic(*id))
}

/// Reads `map<string, string>` into pairs; `None` (with a panic set) on a
/// malformed map.
fn read_string_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, String)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let (Some(k), Some(v)) = (unsafe { read_str(k) }, unsafe { read_str(v) }) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: files must map strings to strings",
            );
            return None;
        };
        out.push((k.to_owned(), v.to_owned()));
    }
    w.pop_roots_to(mark);
    Some(out)
}

/// Reads `map<string, Package>` into pairs of alias and package.
fn read_package_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, PackageArg)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let Some(alias) = (unsafe { read_str(k) }).map(str::to_owned) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: package aliases must be strings",
            );
            return None;
        };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let Some(pkg) = read_package_ptr(w, v) else {
            w.pop_roots_to(mark);
            return None;
        };
        let Some(arg) = package_arg(w, pkg) else {
            w.pop_roots_to(mark);
            throw_user_panic(w, "reflect.Package.compile: unknown package");
            return None;
        };
        out.push((alias, arg));
    }
    w.pop_roots_to(mark);
    Some(out)
}

// ============================================================================
// `_compile`
// ============================================================================

/// `reflect.Package._compile(files, packages) -> CompileArtifact throws
/// reflect.errors.CompilationError`. Completes synchronously.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile")]
pub unsafe extern "C" fn reflect_package_compile(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let files_val = unsafe { arg_at(argv, 0) };
    let packages_val = unsafe { arg_at(argv, 1) };
    let mark = w.root_mark();
    let r_packages = w.push_root(packages_val);
    let Some(files) = read_string_map(w, files_val) else {
        w.pop_roots_to(mark);
        return ptr::null_mut();
    };
    let packages_val = w.get_root(r_packages);
    w.pop_roots_to(mark);
    let Some(packages) = read_package_map(w, packages_val) else {
        return ptr::null_mut();
    };
    match compile_job(w, files, packages) {
        Ok(artifact) => {
            let val = alloc_artifact(w, artifact);
            unsafe { baml_native_rt_set_async_fast_result(worker, &raw const val) }
        }
        Err(diags) => {
            throw_compilation_errors(w, &diags);
            ptr::null_mut()
        }
    }
}

fn compile_job(
    w: &OSWorker,
    files: Vec<(String, String)>,
    packages: Vec<(String, PackageArg)>,
) -> Result<Artifact, Vec<CompileDiagnostic>> {
    let unavailable = |what: &str| {
        vec![CompileDiagnostic::error(
            "E_RUNTIME_COMPILER_UNAVAILABLE",
            format!("reflect.Package.compile is not available: {what}"),
        )]
    };
    let hooks = (*lock(&COMPILER)).ok_or_else(|| unavailable("no compiler is installed"))?;
    let image = lock(&HOST)
        .as_ref()
        .and_then(|h| h.image)
        .ok_or_else(|| unavailable("the program carries no host image"))?;
    let program = program_of(w).ok_or_else(|| unavailable("no program is registered"))?;
    let loaded = program.dynamic_packages().loaded_packages();
    let surfaces: Vec<(u32, &[u8])> = loaded
        .iter()
        .filter_map(|(id, pkg)| {
            let pkg = unsafe { pkg.as_ref() };
            // SAFETY: surfaces live as long as the registry.
            pkg.surface
                .get()
                .map(|s| (*id, unsafe { &*ptr::from_ref(s.bytes()) }))
        })
        .collect();
    let mut reserve = RuntimeReserve {
        host: module_host(),
        ids: None,
        reserved: ReservedModulePlacement::default(),
    };
    let module = (hooks.compile)(CompileJob {
        host_image: image,
        files,
        packages: packages.clone(),
        dynamic_packages: surfaces,
        reserve: &mut reserve,
    })?;
    let reserved = reserve.take_reserved();
    let host = reserve.host.clone();
    Ok(Artifact {
        module,
        host,
        reserved,
        pins: packages,
    })
}

// ============================================================================
// `_finish`
// ============================================================================

use init_driver::{InitCleanup, InitId, spawn_init, take_init_outcome};

enum Phase {
    Start,
    Instantiating,
    Settled,
    Initializing(InitId),
    Done,
}

#[derive(Default)]
struct Shared {
    instantiated: Option<Result<InstantiatedModule, String>>,
    /// Held while `host.instantiate` is in flight so cancelling `_finish`
    /// defers releasing linear memory and function-table slots until the async
    /// instantiate settles.
    pending_reserved: Option<ReservedModulePlacement>,
    init_done: bool,
    cancelled: bool,
    waker: Option<usize>,
    /// Cleanup metadata captured when `Phase::Initializing` starts so a dropped
    /// `_finish` future cancels `$init` and rolls back the staged package
    /// immediately without waiting for unsettled host ops.
    cleanup_program: Option<usize>,
    cleanup_pkg_id: u32,
    init_cleanup: InitCleanup,
}

impl Shared {
    fn run_cancel_cleanup(&mut self) {
        self.init_cleanup.cancel();
        if let Some(prog_addr) = self.cleanup_program.take() {
            // SAFETY: `static_program` lives for the runtime's lifetime.
            let prog =
                unsafe { &*(prog_addr as *const crate::static_materialize::MaterializedProgram) };
            prog.dynamic_packages()
                .rollback_package(self.cleanup_pkg_id);
        }
    }

    fn wake(&mut self) {
        if let Some(w) = self.waker.take() {
            unsafe { baml_native_rt_waker_wake(w as *const c_void) };
        }
    }

    fn set_waker(&mut self, waker: *const c_void) {
        if let Some(old) = self.waker.take() {
            unsafe { baml_native_rt_waker_drop(old as *const c_void) };
        }
        self.waker = Some(unsafe { baml_native_rt_waker_clone(waker) } as usize);
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(old) = self.waker.take() {
            unsafe { baml_native_rt_waker_drop(old as *const c_void) };
        }
    }
}

struct FinishOp {
    phase: Phase,
    artifact: Artifact,
    shared: Arc<Mutex<Shared>>,
    package: Option<ThinPtr<PackageObject>>,
}

/// `reflect.Package._finish(artifact, packages) -> Package throws unknown`.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_8__ufinish")]
pub unsafe extern "C" fn reflect_package_finish(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let artifact_val = unsafe { arg_at(argv, 0) };
    let packages_val = unsafe { arg_at(argv, 1) };
    let mark = w.root_mark();
    let r_artifact = w.push_root(artifact_val);
    let pins = read_package_map(w, packages_val);
    let artifact_val = w.get_root(r_artifact);
    w.pop_roots_to(mark);
    let Some(pins) = pins else {
        return ptr::null_mut();
    };
    let Some(artifact) = take_artifact(artifact_val) else {
        throw_user_panic(
            w,
            "reflect.Package._finish: the artifact is not a CompileArtifact or was already used",
        );
        return ptr::null_mut();
    };
    let mut expected = artifact.pins.clone();
    let mut got = pins;
    expected.sort();
    got.sort();
    if expected != got {
        throw_user_panic(
            w,
            "reflect.Package._finish: packages differ from the ones the artifact was compiled \
             against",
        );
        return ptr::null_mut();
    }
    let op = Box::new(FinishOp {
        phase: Phase::Start,
        artifact,
        shared: Arc::new(Mutex::new(Shared::default())),
        package: None,
    });
    unsafe {
        baml_native_rt_async_start(worker, Box::into_raw(op).cast(), finish_poll, finish_drop)
    }
}

unsafe extern "C" fn finish_drop(fut: *mut c_void) {
    if !fut.is_null() {
        let op = unsafe { Box::from_raw(fut.cast::<FinishOp>()) };
        match op.phase {
            Phase::Instantiating => {
                let mut s = lock(&op.shared);
                s.cancelled = true;
                if s.instantiated.take().is_some() {
                    // Instantiate already settled before cancellation; release
                    // the deferred reserved data and table range immediately.
                    s.pending_reserved = None;
                }
            }
            Phase::Initializing(_) => {
                let mut s = lock(&op.shared);
                s.cancelled = true;
                // Cancel the `$init` root immediately (so no further `$init`
                // frames can execute if an in-flight host op completes later)
                // and roll back the staged package right away without waiting
                // for any unsettled host operation.
                s.run_cancel_cleanup();
            }
            Phase::Start | Phase::Settled | Phase::Done => {}
        }
        drop(op);
    }
}

unsafe extern "C" fn finish_poll(
    fut: *mut c_void,
    waker: *const c_void,
    worker: *mut OSWorker,
    out: *mut Value,
) -> u64 {
    let op = unsafe { &mut *fut.cast::<FinishOp>() };
    let w = unsafe { &mut *worker };
    loop {
        match op.phase {
            Phase::Start => {
                let Some(host) = op.artifact.host.clone().or_else(module_host) else {
                    throw_user_panic(w, "reflect.Package._finish: no module host is installed");
                    return NATIVE_ASYNC_THREW;
                };
                {
                    let mut s = lock(&op.shared);
                    s.set_waker(waker);
                    s.pending_reserved = Some(std::mem::take(&mut op.artifact.reserved));
                }
                op.phase = Phase::Instantiating;
                let shared = Arc::clone(&op.shared);
                host.instantiate(
                    &op.artifact.module,
                    Box::new(move |result| {
                        let mut s = lock(&shared);
                        if s.cancelled {
                            // Instantiate has now settled after cancellation;
                            // release reserved data and reclaim table slots.
                            s.pending_reserved = None;
                        } else {
                            s.instantiated = Some(result);
                            s.wake();
                        }
                    }),
                );
            }
            Phase::Instantiating => {
                let (result, reserved) = {
                    let mut s = lock(&op.shared);
                    let Some(r) = s.instantiated.take() else {
                        s.set_waker(waker);
                        return NATIVE_ASYNC_WAIT;
                    };
                    (r, s.pending_reserved.take().unwrap_or_default())
                };
                // Transition out of `Phase::Instantiating` immediately now that
                // the instantiate callback has settled so error paths release
                // `reserved` via normal `FinishOp` teardown.
                op.phase = Phase::Settled;
                op.artifact.reserved = reserved;
                let module = match result {
                    Ok(m) => m,
                    Err(e) => {
                        throw_user_panic(
                            w,
                            &format!("reflect.Package._finish: instantiating the package: {e}"),
                        );
                        return NATIVE_ASYNC_THREW;
                    }
                };
                let init = module.init;
                if init.is_some() && !init_driver::supports_init(w) {
                    throw_user_panic(
                        w,
                        "reflect.Package._finish: running package init needs the \
                         stackless runtime",
                    );
                    return NATIVE_ASYNC_THREW;
                }
                let registered = match unsafe { register_module(w, &op.artifact.module, &module) } {
                    Ok(res) => res,
                    Err(e) => {
                        throw_user_panic(
                            w,
                            &format!("reflect.Package._finish: registering the package: {e}"),
                        );
                        return NATIVE_ASYNC_THREW;
                    }
                };
                let pkg = registered.package;
                op.package = Some(pkg);
                let mut reserved_table = op.artifact.reserved.table.take();
                let resources = RetainedModuleResources {
                    sites: registered.sites,
                    _reserved_data: op.artifact.reserved.data.take(),
                };
                let pkg_id = op.artifact.module.ids.package;
                match init {
                    Some(init) => {
                        if let Some(program) = program_of(w) {
                            program
                                .dynamic_packages()
                                .attach_package_resources(pkg_id, Box::new(resources));
                        }
                        {
                            let mut s = lock(&op.shared);
                            s.cleanup_program =
                                program_of(w).map(|p| std::ptr::from_ref(p) as usize);
                            s.cleanup_pkg_id = pkg_id;
                        }
                        match unsafe { spawn_init(w, init, &op.shared, waker) } {
                            Some(id) => {
                                // `$init` is now scheduled and may escape callables referencing
                                // its function-table entries or runtime ids, so commit them.
                                if let Some(t) = reserved_table.as_mut() {
                                    t.disarm();
                                }
                                op.artifact.reserved.disarm_identities();
                                op.phase = Phase::Initializing(id);
                            }
                            None => {
                                if let Some(program) = program_of(w) {
                                    // Init never ran so no callable from this package could have
                                    // escaped; detach resources so sites are retired, module data
                                    // is freed, and table slots are reclaimed immediately.
                                    let detached =
                                        program.dynamic_packages().detach_package_resources(pkg_id);
                                    program.dynamic_packages().rollback_package(pkg_id);
                                    drop(detached);
                                    drop(reserved_table);
                                    w.ext.virtual_cache.clear();
                                }
                                throw_user_panic(
                                    w,
                                    "reflect.Package._finish: running package init needs the \
                                     stackless runtime",
                                );
                                return NATIVE_ASYNC_THREW;
                            }
                        }
                    }
                    None => {
                        if let Some(t) = reserved_table.as_mut() {
                            t.disarm();
                        }
                        op.artifact.reserved.disarm_identities();
                        lock(&PLACEMENTS).push(op.artifact.module.ids);
                        if let Some(program) = program_of(w) {
                            program
                                .dynamic_packages()
                                .attach_package_resources(pkg_id, Box::new(resources));
                            program.dynamic_packages().publish_package(pkg_id, pkg);
                        }
                        op.phase = Phase::Done;
                    }
                }
            }
            Phase::Settled => {
                throw_user_panic(
                    w,
                    "reflect.Package._finish: polled after settled instantiation error",
                );
                return NATIVE_ASYNC_THREW;
            }
            Phase::Initializing(id) => {
                {
                    let mut s = lock(&op.shared);
                    if !s.init_done {
                        s.set_waker(waker);
                        return NATIVE_ASYNC_WAIT;
                    }
                }
                match take_init_outcome(w, id) {
                    InitOutcome::Pending => return NATIVE_ASYNC_WAIT,
                    InitOutcome::Threw(value, context) => {
                        if let Some(program) = program_of(w) {
                            // `rollback_package` moves the attached `RetainedModuleResources`
                            // into `rolled_back_programs` so any callable carried by the thrown
                            // exception keeps static data and safepoints valid until teardown.
                            program
                                .dynamic_packages()
                                .rollback_package(op.artifact.module.ids.package);
                            w.ext.virtual_cache.clear();
                        }
                        op.phase = Phase::Done;
                        w.rethrow_exception(value, context);
                        return NATIVE_ASYNC_THREW;
                    }
                    InitOutcome::Ok => {
                        lock(&PLACEMENTS).push(op.artifact.module.ids);
                        if let (Some(program), Some(pkg)) = (program_of(w), op.package) {
                            program
                                .dynamic_packages()
                                .publish_package(op.artifact.module.ids.package, pkg);
                        }
                        op.phase = Phase::Done;
                    }
                }
            }
            Phase::Done => {
                let pkg = op.package.expect("a finished load has a package");
                let val = alloc_package_val(w, pkg);
                if !out.is_null() {
                    unsafe { *out = val };
                }
                return NATIVE_ASYNC_DONE;
            }
        }
    }
}

struct RegisteredModule {
    package: ThinPtr<PackageObject>,
    sites: Option<(u32, u32)>,
}

/// Registers an instantiated module: validates static tables, registers its
/// safepoint sites, then merges its metadata (retiring sites if merge fails).
unsafe fn register_module(
    w: &mut OSWorker,
    compiled: &CompiledModule,
    module: &InstantiatedModule,
) -> Result<RegisteredModule, String> {
    if module.tables.is_null() {
        return Err("instantiated module has no static tables".to_owned());
    }
    let registered_sites = if !module.site_table.is_null() {
        let count = unsafe {
            bex2_heap::register_module_sites_raw_counted(module.site_base, module.site_table)
        }
        .map_err(|e| e.to_string())?;
        (count != 0).then_some((module.site_base, count))
    } else {
        None
    };
    let tables = unsafe { &*module.tables };
    let loaded = match unsafe {
        register_dynamic_program_with_publish(
            w,
            DynamicModule {
                meta_bytes: module.meta,
                fn_ptrs: module.fn_ptrs,
                tables,
                keys: &module.keys,
                package_id: compiled.ids.package,
                globals_end: module.globals_end,
                surface: Some(compiled.surface.clone().into_boxed_slice()),
            },
            false,
        )
    } {
        Ok(loaded) => loaded,
        Err(e) => {
            if let Some((site_base, site_count)) = registered_sites {
                bex2_heap::unregister_module_sites(site_base, site_count);
            }
            return Err(e.to_string());
        }
    };
    Ok(RegisteredModule {
        package: loaded.package,
        sites: registered_sites,
    })
}

#[cfg_attr(not(stackless), allow(dead_code))]
enum InitOutcome {
    Pending,
    Ok,
    Threw(Value, Value),
}

#[cfg(stackless)]
mod init_driver {
    use std::{
        ffi::c_void,
        sync::{Arc, Mutex},
    };

    use bex2_abi::{OSWorker, ProgramInitFn};
    use bex2_scheduler::RootTaskOutcome;

    use super::{InitOutcome, Shared, lock};

    pub(super) type InitId = bex2_scheduler::RootTaskId;

    #[derive(Default)]
    pub(super) struct InitCleanup {
        init_id: Option<InitId>,
        scheduler: Option<usize>,
    }

    impl InitCleanup {
        pub(super) fn cancel(&mut self) {
            if let (Some(sched_addr), Some(id)) = (self.scheduler.take(), self.init_id.take()) {
                // SAFETY: scheduler lives for the runtime's lifetime.
                let sched = unsafe { &*(sched_addr as *const bex2_scheduler::Scheduler) };
                sched.cancel_root_task(id);
            }
        }
    }

    pub(super) fn supports_init(w: &OSWorker) -> bool {
        bex2_scheduler::Scheduler::from_worker(w).is_some()
    }

    pub(super) unsafe fn spawn_init(
        w: &mut OSWorker,
        init: ProgramInitFn,
        shared: &Arc<Mutex<Shared>>,
        waker: *const c_void,
    ) -> Option<InitId> {
        let scheduler = bex2_scheduler::Scheduler::from_worker(w)?;
        {
            let mut s = lock(shared);
            s.set_waker(waker);
            s.init_cleanup.scheduler = Some(std::ptr::from_ref(scheduler) as usize);
        }
        let shared_cb = Arc::clone(shared);
        let on_done = Box::new(move || {
            let mut s = lock(&shared_cb);
            s.init_done = true;
            if s.cancelled {
                s.run_cancel_cleanup();
            } else {
                s.wake();
            }
        });
        // A wasm program module's init entry point is a `TrampolineFn`; the
        // descriptor word is the same either way.
        #[cfg(target_family = "wasm")]
        let id = unsafe {
            scheduler.spawn_package_init_trampoline(
                std::mem::transmute::<ProgramInitFn, bex2_abi::TrampolineFn>(init),
                on_done,
            )
        };
        #[cfg(not(target_family = "wasm"))]
        let id = unsafe { scheduler.spawn_package_init(init, on_done) };
        {
            let mut s = lock(shared);
            s.init_cleanup.init_id = Some(id);
            if s.cancelled && s.init_done {
                s.run_cancel_cleanup();
            }
        }
        Some(id)
    }

    pub(super) fn take_init_outcome(w: &OSWorker, id: InitId) -> InitOutcome {
        let Some(scheduler) = bex2_scheduler::Scheduler::from_worker(w) else {
            return InitOutcome::Pending;
        };
        match scheduler.take_root_outcome(id) {
            None | Some(RootTaskOutcome::Pending) => InitOutcome::Pending,
            Some(RootTaskOutcome::Returned(_)) => InitOutcome::Ok,
            Some(RootTaskOutcome::Threw { value, context }) => InitOutcome::Threw(value, context),
        }
    }
}

#[cfg(not(stackless))]
mod init_driver {
    use std::{
        ffi::c_void,
        sync::{Arc, Mutex},
    };

    use bex2_abi::{OSWorker, ProgramInitFn};

    use super::{InitOutcome, Shared};

    pub(super) type InitId = u64;

    /// Zero-sized on stackful targets (dynamic `$init` requires the stackless scheduler).
    #[derive(Default)]
    pub(super) struct InitCleanup;

    impl InitCleanup {
        #[inline]
        #[allow(clippy::unused_self)]
        pub(super) fn cancel(&mut self) {}
    }

    pub(super) fn supports_init(_w: &OSWorker) -> bool {
        false
    }

    pub(super) unsafe fn spawn_init(
        _w: &mut OSWorker,
        _init: ProgramInitFn,
        _shared: &Arc<Mutex<Shared>>,
        _waker: *const c_void,
    ) -> Option<InitId> {
        None
    }

    pub(super) fn take_init_outcome(_w: &OSWorker, _id: InitId) -> InitOutcome {
        InitOutcome::Ok
    }
}

// ============================================================================
// Wasm module host
// ============================================================================

/// Operation ids of instantiations the runtime starts. They are at or above
/// `0x8000_0000`, the range `baml_native_rt::host` routes to the foreign
/// completion handler.
pub const FOREIGN_OP_BASE: u32 = 0x8000_0000;

static PENDING: Mutex<Vec<(u32, InstantiateDone)>> = Mutex::new(Vec::new());
static NEXT_OP: Mutex<u32> = Mutex::new(FOREIGN_OP_BASE);

/// Registers a completion callback for an instantiation and returns its
/// operation id; [`complete_foreign`] with that id runs it. A
/// [`ModuleHost`] that instantiates asynchronously uses this.
pub fn start_foreign_op(done: InstantiateDone) -> u32 {
    let mut next = lock(&NEXT_OP);
    let op = *next;
    *next = if op == u32::MAX {
        FOREIGN_OP_BASE
    } else {
        op + 1
    };
    lock(&PENDING).push((op, done));
    op
}

/// The completion of an instantiation the runtime started.
///
/// `status` 1 (`End`) carries the instance's `BAML_PROGRAM` export, the
/// descriptor address, as 4 little-endian bytes; `status` 2 (`Error`) carries
/// a UTF-8 message. Unknown ids are ignored.
///
/// # Safety
/// When `status == 1`, `data` must contain the 4-byte little-endian linear
/// memory address of a live, initialized dynamic module's `BAML_PROGRAM`
/// descriptor in this address space.
pub unsafe fn complete_foreign(op: u32, status: u32, data: &[u8]) {
    let done = {
        let mut pending = lock(&PENDING);
        let Some(i) = pending.iter().position(|(id, _)| *id == op) else {
            return;
        };
        pending.swap_remove(i).1
    };
    let result = match status {
        1 => match <[u8; 4]>::try_from(data) {
            Ok(b) => unsafe { describe_instantiated(u32::from_le_bytes(b)) },
            Err(_) => Err("instantiate completion has no descriptor address".to_owned()),
        },
        _ => Err(String::from_utf8_lossy(data).into_owned()),
    };
    done(result);
}

/// Reads the descriptor of an instantiated dynamic module at `addr`.
///
/// # Safety
/// `addr` must be the `BAML_PROGRAM` export of an instantiated module in
/// this address space.
pub unsafe fn describe_instantiated(addr: u32) -> Result<InstantiatedModule, String> {
    let desc = unsafe { ProgramDescriptor::read(addr as usize as *const u32) }
        .map_err(|e| e.to_string())?;
    if !desc.is_dynamic() {
        return Err("the module's descriptor is not a dynamic module's".to_owned());
    }
    let slice = |a: u32, len: usize| -> &'static [u8] {
        if len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(a as usize as *const u8, len) }
        }
    };
    let keys: StaticLinkKeys =
        borsh::from_slice(slice(desc.link_keys_addr, desc.link_keys_len as usize))
            .map_err(|e| format!("link keys: {e}"))?;
    // Function pointer tables hold native pointer-width `Option<FnPtr>` entries
    // (4 bytes on wasm32, 8 bytes on 64-bit), matching `*const u8` directly with
    // zero allocation or leaking.
    let fn_ptrs: &'static [*const u8] = if desc.fn_ptrs_count == 0 {
        &[]
    } else {
        // SAFETY: `fn_ptrs_addr` points to `fn_ptrs_count` static pointer-width slots.
        unsafe {
            std::slice::from_raw_parts(
                desc.fn_ptrs_addr as usize as *const *const u8,
                desc.fn_ptrs_count as usize,
            )
        }
    };
    let init = (desc.init_trampoline != 0).then(|| unsafe {
        std::mem::transmute::<usize, ProgramInitFn>(desc.init_trampoline as usize)
    });
    unsafe {
        InstantiatedModule::new(
            slice(desc.static_meta_addr, desc.static_meta_len as usize),
            fn_ptrs,
            desc.static_tables_addr as usize as *const StaticRuntimeTables,
            keys,
            init,
            if desc.site_table_addr == 0 {
                ptr::null()
            } else {
                desc.site_table_addr as usize as *const u32
            },
            desc.site_base,
            desc.global_count,
        )
    }
}

#[cfg(target_family = "wasm")]
pub mod wasm_host {
    //! The [`ModuleHost`] of the wasm runtime.

    use super::{CompiledModule, InstantiateDone, ModuleHost, start_foreign_op};

    #[link(wasm_import_module = "baml_host")]
    unsafe extern "C" {
        /// Starts instantiating the module `bytes_ptr[..bytes_len]` against
        /// the runtime instance; completes `op` (see `complete_foreign`).
        fn instantiate(op: u32, bytes_ptr: *const u8, bytes_len: usize);
        /// Grows the runtime's function table by `delta` null slots and
        /// returns the previous length, or -1.
        fn table_grow(delta: u32) -> i32;
    }

    /// Instantiates through the `baml_host` imports.
    pub struct WasmModuleHost;

    impl ModuleHost for WasmModuleHost {
        fn reserve_data(&self, len: u32, align: u32) -> Result<u32, String> {
            if len == 0 {
                return Err("cannot reserve zero bytes of module data".to_owned());
            }
            let layout = std::alloc::Layout::from_size_align(len as usize, align as usize)
                .map_err(|e| e.to_string())?;
            // SAFETY: non-zero size; released via `release_data` on rollback,
            // otherwise lives for the duration of the runtime.
            let p = unsafe { std::alloc::alloc_zeroed(layout) };
            if p.is_null() {
                return Err("out of memory reserving module data".to_owned());
            }
            // Addresses are 32 bits wide on wasm32, the only target of this host.
            #[allow(clippy::cast_possible_truncation)]
            let addr = p as usize as u32;
            Ok(addr)
        }

        unsafe fn release_data(&self, addr: u32, len: u32, align: u32) {
            if addr == 0 || len == 0 {
                return;
            }
            if let Ok(layout) = std::alloc::Layout::from_size_align(len as usize, align as usize) {
                // SAFETY: caller upholds `ModuleHost::release_data`'s contract
                // that `addr` came from a live `reserve_data(len, align)` call.
                unsafe { std::alloc::dealloc(addr as usize as *mut u8, layout) };
            }
        }

        fn grow_table(&self, n: u32) -> Result<u32, String> {
            // SAFETY: host import.
            let old = unsafe { table_grow(n) };
            u32::try_from(old).map_err(|_| "the host could not grow the table".to_owned())
        }

        fn instantiate(&self, module: &CompiledModule, done: InstantiateDone) {
            let op = start_foreign_op(done);
            // SAFETY: the host copies the bytes before returning.
            unsafe { instantiate(op, module.bytes.as_ptr(), module.bytes.len()) };
        }
    }
}

#[cfg(test)]
mod identity_reclaim_tests {
    use super::*;

    struct FailingDataHost;

    impl ModuleHost for FailingDataHost {
        fn reserve_data(&self, _len: u32, _align: u32) -> Result<u32, String> {
            Err("oversized module data".to_owned())
        }

        fn grow_table(&self, _n: u32) -> Result<u32, String> {
            Ok(0)
        }

        fn instantiate(&self, _module: &CompiledModule, _done: InstantiateDone) {}
    }

    #[test]
    fn failed_compile_reclaims_package_type_global_and_module_identities() {
        // Guard with a tiny host budget near u32::MAX so any leak exhausts on
        // the second attempt.
        set_host_extents(
            None,
            u32::MAX - 2,
            u32::MAX - 4,
            u32::MAX - 4,
            u32::MAX - 4,
            u32::MAX - 4,
        );
        let host: Arc<dyn ModuleHost> = Arc::new(FailingDataHost);

        for _ in 0..10 {
            let mut reserve = RuntimeReserve {
                host: Some(Arc::clone(&host)),
                ids: None,
                reserved: ReservedModulePlacement::default(),
            };
            let ids = reserve
                .ids(3, 3)
                .expect("ids should be reclaimed across failures");
            assert_eq!(ids.package, u32::MAX - 2);
            assert_eq!(ids.type_def_base, u32::MAX - 4);
            assert_eq!(ids.global_base, u32::MAX - 4);
            assert!(reserve.module(1024, 2, 3, 3).is_err());
            // Dropping `reserve` must reclaim the ids reserved in `ids()`.
        }

        // Also test out-of-order reclamation via `IdSpace` directly.
        let mut space = IdSpace::new();
        space.reset(10);
        let a = space.alloc(3).unwrap();
        let b = space.alloc(2).unwrap();
        let c = space.alloc(4).unwrap();
        assert_eq!((a, b, c), (10, 13, 15));
        // Release middle and tail; tail shrinks `next`, middle is reused cleanly.
        space.release(b, 2);
        space.release(c, 4);
        assert_eq!(space.next, 13);
        assert!(space.free.is_empty());
        // Release head while keeping a later live range.
        let d = space.alloc(5).unwrap();
        assert_eq!(d, 13);
        space.release(a, 3);
        assert_eq!(space.alloc(3), Some(10));
    }
}

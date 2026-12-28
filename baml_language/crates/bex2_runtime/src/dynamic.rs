//! Packages loaded at run time (`reflect.Package.compile`).
//!
//! A dynamically loaded program module describes, in its
//! [`StaticProgramMetadata`], every declaration its code refers to: those of
//! the new package and those of packages that are already loaded. Merge-mode
//! registration materializes that metadata with every already-known
//! declaration bound to its existing object, so that a class, function, or
//! interface has one object however many modules describe it.
//!
//! Identity:
//!
//! - classes, enums, interfaces, type aliases: the type tag;
//! - functions: `(runtime package id, function index in package)` from the
//!   module's [`StaticLinkKeys`]; class hook adapters and lambdas have no key
//!   and are always created;
//! - impl rules: `(owner runtime package id, rule index in package)`;
//! - packages: the runtime package id;
//! - globals: the slot.
//!
//! The registry lives in the host program's [`MaterializedProgram`], the one
//! the runtime's `static_program` points at. Every lookup that used to stop at
//! the host program (`class_hooks`, `type_template`, `type_object`,
//! `interface_assoc_names`, `interface_requires`, packages by id) falls back
//! to it.

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    ptr::NonNull,
    sync::{
        PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use baml_type::{TyTemplate, TyTemplateInterface};
use bex2_abi::{OSWorker, StaticLinkKeys, StaticProgramMetadata, StaticRuntimeTables};
use bex2_heap::impl_rule_table_alloc_size;
use bex2_heap_types::{
    ClassObject, EnumObject, ImplRuleObject, ImplRuleTableObject, InterfaceObject, MapEntry,
    ObjectLayout, PackageArena, PackageObject, PackageSurface, RawFunctionObject, ThinPtr,
    TombstoneObject, TypeAliasObject, TypeHead, TypeObject, TypeTag, write_header,
};

use crate::static_materialize::{
    Binding, BoundMaterialization, ClassHooks, MaterializedProgram, materialize_bound,
};

/// Why a dynamic module could not be registered.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LoadError {
    #[error("no static program is registered")]
    NoHostProgram,
    #[error("the module's static metadata does not decode: {0}")]
    BadMetadata(String),
    #[error("the module's link keys do not match its metadata: {0}")]
    BadLinkKeys(&'static str),
    #[error("the module refers to package {0}, which is not loaded")]
    MissingPackage(u32),
    #[error("the module defines package {0}, which is already loaded")]
    DuplicatePackage(u32),
    #[error("the module does not define package {0}")]
    PackageNotDefined(u32),
    #[error("type index range {base}..{end} overlaps a registered module")]
    TypeIndexOverlap { base: u32, end: u32 },
    #[error("bound class `{0}` has a different field layout than the host runtime")]
    ClassLayoutMismatch(String),
    #[error("class type tag {0} is retained by a rolled-back package and cannot be reused")]
    RetainedClassTagReuse(u64),
    #[error("global slot {0} is already owned by a registered scion")]
    GlobalSlotOverlap(u32),
}

/// One dynamically loaded program module, as its descriptor describes it.
pub struct DynamicModule<'a> {
    pub meta_bytes: &'a [u8],
    pub fn_ptrs: &'a [*const u8],
    pub tables: &'a StaticRuntimeTables,
    pub keys: &'a StaticLinkKeys,
    /// Runtime id of the package the module defines and returns.
    pub package_id: u32,
    /// One past the last global slot the module uses.
    pub globals_end: u32,
    /// Serialized compile surface to attach to the new package, if any.
    pub surface: Option<Box<[u8]>>,
}

/// What [`register_dynamic_program`] produced.
#[derive(Clone, Copy, Debug)]
pub struct LoadedPackage {
    pub package: ThinPtr<PackageObject>,
}

struct ProgramEntry {
    package_id: u32,
    program: Box<MaterializedProgram>,
    type_base: u32,
    type_end: u32,
    /// Opaque module resources (safepoint site registration + reserved linear
    /// memory block) kept alive until [`Registry::release`].
    resources: Option<Box<dyn Any + Send + Sync>>,
}

struct RolledBackProgram {
    program: Box<MaterializedProgram>,
    type_base: u32,
    type_end: u32,
    /// Retained alongside the rolled-back program so any callable carried by a
    /// thrown initializer exception (or escaped before cancellation) can still
    /// read static module data and hit safepoints until [`Registry::release`].
    resources: Option<Box<dyn Any + Send + Sync>>,
}

struct ScionArenaEntry {
    package_id: u32,
    arena: ThinPtr<PackageArena>,
    packages: Box<[usize]>,
    tag_base: u64,
    tag_end: u64,
    type_base: u32,
    type_end: u32,
    global_base: u32,
    global_end: u32,
    type_templates: Box<[Option<TyTemplate<TypeHead>>]>,
    interface_assoc_names: HashMap<usize, Box<[baml_type::Name]>>,
    interface_requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>>,
    diagnostics: Box<[crate::runtime_compile::CompileDiagnostic]>,
    resources: Option<Box<dyn Any + Send + Sync>>,
}

/// Parameters for registering a newly grafted [`bex2_abi::Scion`] in [`Registry`].
pub(crate) struct RegisterScionParams {
    pub package_id: u32,
    pub arena: ThinPtr<PackageArena>,
    pub packages: Vec<ThinPtr<PackageObject>>,
    pub tag_base: u64,
    pub own_tags: u32,
    pub type_base: u32,
    pub type_end: u32,
    pub global_base: u32,
    pub own_globals: u32,
    pub type_templates: Box<[Option<TyTemplate<TypeHead>>]>,
    pub interface_assoc_names: HashMap<usize, Box<[baml_type::Name]>>,
    pub interface_requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>>,
    pub diagnostics: Box<[crate::runtime_compile::CompileDiagnostic]>,
    pub resources: Option<Box<dyn Any + Send + Sync>>,
    pub staged: bool,
}

#[derive(Default)]
struct PackageRollback {
    classes: Vec<u64>,
    enums: Vec<u64>,
    interfaces: Vec<u64>,
    rules: Vec<(u32, u32)>,
    aliases: Vec<u64>,
    functions: Vec<(u32, u32)>,
    packages: Vec<u32>,
    appended_rules: Vec<(ThinPtr<InterfaceObject>, Vec<ThinPtr<ImplRuleObject>>)>,
}

#[derive(Default)]
struct Inner {
    indexed_host: bool,
    host_keys: Option<StaticLinkKeys>,
    classes: HashMap<u64, ThinPtr<ClassObject>>,
    enums: HashMap<u64, ThinPtr<EnumObject>>,
    interfaces: HashMap<u64, ThinPtr<InterfaceObject>>,
    aliases: HashMap<u64, ThinPtr<TypeAliasObject>>,
    functions: HashMap<(u32, u32), ThinPtr<RawFunctionObject>>,
    rules: HashSet<(u32, u32)>,
    packages: HashMap<u32, ThinPtr<PackageObject>>,
    /// Hooks of classes created by dynamic modules, by type tag.
    class_hooks: HashMap<u64, ClassHooks>,
    /// Class tags owned by rolled-back packages whose hooks/rules remain live
    /// for escaped instances until [`Registry::release`]; never reusable by new
    /// registrations.
    retained_class_tags: HashSet<u64>,
    programs: Vec<ProgramEntry>,
    /// Rolled-back programs kept alive until [`Registry::release`] so borrowed
    /// `&TyTemplate` / `&[Name]` slices and static data used by any escaped
    /// callable cannot dangle.
    rolled_back_programs: Vec<RolledBackProgram>,
    /// Rolled-back packages kept alive for lexical `reflect.Package.current()`
    /// calls from escaped callables without exposing them in `loaded_packages()`
    /// or mount binding.
    rolled_back_packages: HashMap<u32, ThinPtr<PackageObject>>,
    /// Backing buffers of `PackageSurface` objects attached to rolled-back
    /// packages, kept alive until [`Registry::release`].
    rolled_back_surfaces: Vec<Box<[u8]>>,
    /// Per-package undo records for packages staged before `$init` completes.
    pending_rollbacks: HashMap<u32, PackageRollback>,
    /// Rule tables installed as `dynamic_rules`, keyed by allocation pointer -> byte size.
    rule_tables: HashMap<usize, usize>,
    surfaces: HashMap<u32, Box<[u8]>>,
    /// Dynamic packages in load order.
    loaded: Vec<(u32, ThinPtr<PackageObject>)>,
    /// Next unallocated nominal type tag for grafted scions.
    next_type_tag: u64,
    /// Nominal type-tag ranges `[base..end)` reserved by pending uncommitted
    /// scions, preventing collisions with legacy or concurrent scion loads.
    reserved_tag_ranges: Vec<(u64, u64)>,
    /// Next unallocated runtime package id for grafted scions.
    next_package_id: u32,
    /// Package IDs reserved by pending/live/rolled-back scions or legacy modules,
    /// preventing either loader from reusing or overwriting an ID.
    reserved_package_ids: HashSet<u32>,
    /// Next unallocated type template index for grafted scions.
    next_type_index: u32,
    /// Type index ranges `[base..end)` reserved by pending uncommitted scions,
    /// removed on drop/abort or replaced by `scions` on commit.
    reserved_type_ranges: Vec<(u32, u32)>,
    /// High-water mark of reserved global slot indices for grafted scions.
    next_global_slot: u32,
    /// Global slot ranges `[base..end)` reserved by pending uncommitted scions,
    /// removed on drop/abort or promoted into `scions` on commit.
    reserved_global_ranges: Vec<(u32, u32)>,
    /// Reclaimed `(base, count)` global slot ranges from failed/cancelled
    /// uncommitted scion grafts, kept sorted by `base` and merged.
    free_global_ranges: Vec<(u32, u32)>,
    /// Live grafted scion arenas.
    scions: Vec<ScionArenaEntry>,
    /// Rolled-back scion arenas retained until [`Registry::release`] so escaped
    /// instances/callables never dangle.
    rolled_back_scions: Vec<ScionArenaEntry>,
}

/// The dynamic-package registry of a host program.
#[derive(Default)]
pub struct Registry {
    /// Lock-free fast-path guards so static-only programs never acquire `inner`.
    has_dynamic_hooks: AtomicBool,
    has_dynamic_programs: AtomicBool,
    /// Monotonically bumped whenever dynamic impl rules are installed or rolled
    /// back so per-worker `virtual_cache` entries are invalidated even when
    /// rollback runs on a background cancellation path without `&mut OSWorker`.
    virtual_cache_epoch: AtomicU64,
    inner: RwLock<Inner>,
}

// SAFETY: the pointers refer to arena objects that live as long as the
// registry; access goes through the lock.
unsafe impl Send for Registry {}
unsafe impl Sync for Registry {}

impl Registry {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records the link keys of the host program, so that dynamic modules
    /// bind to its functions and impl rules instead of duplicating them.
    /// Without them the host's packages are taken to have runtime ids equal
    /// to their indices, and its functions and rules are not shared.
    pub fn set_host_link_keys(&self, keys: StaticLinkKeys) {
        let mut inner = self.write();
        assert!(
            !inner.indexed_host,
            "host link keys must be set before the first dynamic load"
        );
        inner.host_keys = Some(keys);
    }

    pub(crate) fn virtual_cache_epoch(&self) -> u64 {
        self.virtual_cache_epoch.load(Ordering::Acquire)
    }

    pub(crate) fn class_hooks(&self, tag: TypeTag) -> Option<ClassHooks> {
        if !self.has_dynamic_hooks.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.read();
        inner.class_hooks.get(&tag.raw()).copied()
    }

    /// The module owning runtime type index `ty_idx` and the index within it.
    /// Searches both live and rolled-back programs so any callable carried by a
    /// thrown initializer exception can still resolve its relocated type
    /// indices without exposing rolled-back packages to discovery or mounting.
    fn type_program(&self, ty_idx: usize) -> Option<(&MaterializedProgram, usize)> {
        if !self.has_dynamic_programs.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.read();
        let idx = u32::try_from(ty_idx).ok()?;
        if let Some(entry) = inner
            .programs
            .iter()
            .find(|e| e.type_base <= idx && idx < e.type_end)
        {
            let program: *const MaterializedProgram = &raw const *entry.program;
            // SAFETY: programs are boxed and never removed before `release`,
            // which takes the host program by value.
            return Some((unsafe { &*program }, (idx - entry.type_base) as usize));
        }
        let entry = inner
            .rolled_back_programs
            .iter()
            .find(|e| e.type_base <= idx && idx < e.type_end)?;
        let program: *const MaterializedProgram = &raw const *entry.program;
        // SAFETY: rolled-back programs are boxed and kept alive until `release`.
        Some((unsafe { &*program }, (idx - entry.type_base) as usize))
    }

    pub(crate) fn type_template(&self, ty_idx: usize) -> Option<&TyTemplate<TypeHead>> {
        if !self.has_dynamic_programs.load(Ordering::Relaxed) {
            return None;
        }
        if let Some((program, local)) = self.type_program(ty_idx) {
            return program.type_template(local);
        }
        let inner = self.read();
        let idx = u32::try_from(ty_idx).ok()?;
        for entry in inner.scions.iter().chain(inner.rolled_back_scions.iter()) {
            if entry.type_base <= idx && idx < entry.type_end {
                let local = (idx - entry.type_base) as usize;
                let slice: *const [Option<TyTemplate<TypeHead>>] = &raw const *entry.type_templates;
                // SAFETY: `type_templates` is boxed and never moved or dropped before `release`.
                return unsafe { (&*slice).get(local)?.as_ref() };
            }
        }
        None
    }

    pub(crate) fn type_object(&self, ty_idx: usize) -> Option<ThinPtr<TypeObject>> {
        let (program, local) = self.type_program(ty_idx)?;
        program.type_object(local)
    }

    pub(crate) fn interface_assoc_names(
        &self,
        iface: ThinPtr<InterfaceObject>,
    ) -> Option<&[baml_type::Name]> {
        if !self.has_dynamic_programs.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.read();
        for entry in &inner.programs {
            let program: *const MaterializedProgram = &raw const *entry.program;
            // SAFETY: as in `type_program`.
            let names = unsafe { &*program }.interface_assoc_names(iface);
            if !names.is_empty() {
                return Some(names);
            }
        }
        for entry in &inner.rolled_back_programs {
            let program: *const MaterializedProgram = &raw const *entry.program;
            // SAFETY: rolled-back programs are boxed and kept alive until `release`.
            let names = unsafe { &*program }.interface_assoc_names(iface);
            if !names.is_empty() {
                return Some(names);
            }
        }
        let key = iface.addr().as_ptr() as usize;
        for entry in inner.scions.iter().chain(inner.rolled_back_scions.iter()) {
            if let Some(names) = entry.interface_assoc_names.get(&key) {
                let slice: *const [baml_type::Name] = &raw const **names;
                // SAFETY: boxed slice inside `ScionArenaEntry` is never moved or dropped before `release`.
                return Some(unsafe { &*slice });
            }
        }
        None
    }

    pub(crate) fn interface_requires(
        &self,
        iface: ThinPtr<InterfaceObject>,
    ) -> Option<&[TyTemplateInterface<TypeHead>]> {
        if !self.has_dynamic_programs.load(Ordering::Relaxed) {
            return None;
        }
        let inner = self.read();
        for entry in &inner.programs {
            let program: *const MaterializedProgram = &raw const *entry.program;
            // SAFETY: as in `type_program`.
            let reqs = unsafe { &*program }.interface_requires_local(iface);
            if !reqs.is_empty() {
                return Some(reqs);
            }
        }
        for entry in &inner.rolled_back_programs {
            let program: *const MaterializedProgram = &raw const *entry.program;
            // SAFETY: rolled-back programs are boxed and kept alive until `release`.
            let reqs = unsafe { &*program }.interface_requires_local(iface);
            if !reqs.is_empty() {
                return Some(reqs);
            }
        }
        let key = iface.addr().as_ptr() as usize;
        for entry in inner.scions.iter().chain(inner.rolled_back_scions.iter()) {
            if let Some(reqs) = entry.interface_requires.get(&key) {
                let slice: *const [TyTemplateInterface<TypeHead>] = &raw const **reqs;
                // SAFETY: boxed slice inside `ScionArenaEntry` is never moved or dropped before `release`.
                return Some(unsafe { &*slice });
            }
        }
        None
    }

    /// Publishes a dynamically registered package into `loaded_packages()`
    /// once its `$init` has succeeded so subsequent compilations and lookups
    /// can depend on it.
    pub fn publish_package(&self, package_id: u32, pkg: ThinPtr<PackageObject>) {
        let mut inner = self.write();
        inner.pending_rollbacks.remove(&package_id);
        inner.packages.insert(package_id, pkg);
        if !inner.loaded.iter().any(|(id, _)| *id == package_id) {
            inner.loaded.push((package_id, pkg));
        }
    }

    /// Rolls back a dynamically registered package (e.g. when its `$init` throws
    /// or is cancelled), undoing every registry mutation performed for it:
    /// declarations, impl rules, appended interface rule tables, surface bytes,
    /// and type-index / program visibility.
    pub fn rollback_package(&self, package_id: u32) {
        let mut inner = self.write();
        if let Some(pkg) = inner.packages.remove(&package_id) {
            inner.rolled_back_packages.insert(package_id, pkg);
        }
        inner.loaded.retain(|(id, _)| *id != package_id);
        if let Some(surf) = inner.surfaces.remove(&package_id) {
            inner.rolled_back_surfaces.push(surf);
        }

        if let Some(rb) = inner.pending_rollbacks.remove(&package_id) {
            for tag in &rb.classes {
                inner.classes.remove(tag);
                inner.retained_class_tags.insert(*tag);
                // Retain `class_hooks` until `release`: escaped instances from
                // a failed `$init` still rely on their `ToString`/`Equals`/`Hash`
                // hooks, and `retained_class_tags` rejects any reuse of `tag`.
            }
            for tag in &rb.enums {
                inner.enums.remove(tag);
                inner.retained_class_tags.insert(*tag);
            }
            for tag in rb.interfaces {
                inner.interfaces.remove(&tag);
                inner.retained_class_tags.insert(tag);
            }
            for key in rb.rules {
                inner.rules.remove(&key);
            }
            for tag in rb.aliases {
                inner.aliases.remove(&tag);
                inner.retained_class_tags.insert(tag);
            }
            for key in rb.functions {
                inner.functions.remove(&key);
            }
            for pid in rb.packages {
                if let Some(pkg) = inner.packages.remove(&pid) {
                    inner.rolled_back_packages.insert(pid, pkg);
                }
                inner.loaded.retain(|(id, _)| *id != pid);
            }
            let rb_tags: HashSet<u64> = rb
                .classes
                .iter()
                .copied()
                .chain(rb.enums.iter().copied())
                .collect();
            for (iface, added_rules) in rb.appended_rules {
                // Keep appended impl rules whose target pattern references a
                // nominal type owned by the rolled-back package: those tags are
                // monotonically reserved (never reused), and escaped instances
                // from a failed `$init` still rely on interface dispatch until
                // `release`. Remove any other rules so a rolled-back package
                // cannot affect preexisting host or published types.
                let remove_addrs: HashSet<usize> = added_rules
                    .iter()
                    .filter(|r| {
                        let rule = unsafe { r.as_ref() };
                        let mentions_rb =
                            ty_template_mentions_any_tag(&rule.for_ty_pattern, &rb_tags)
                                || unsafe { rule.interface_args.as_slice_unchecked() }
                                    .iter()
                                    .any(|arg| ty_template_mentions_any_tag(arg, &rb_tags));
                        !mentions_rb
                    })
                    .map(|r| r.addr().as_ptr() as usize)
                    .collect();
                if remove_addrs.is_empty() {
                    continue;
                }
                let iface_ref = unsafe { iface.as_ref() };
                let prev_table = iface_ref.dynamic_rules().load();
                if let Some(old_table) = prev_table {
                    let remaining: Vec<ThinPtr<ImplRuleObject>> = unsafe { old_table.as_ref() }
                        .rules()
                        .iter()
                        .copied()
                        .filter(|r| !remove_addrs.contains(&(r.addr().as_ptr() as usize)))
                        .collect();
                    let next_table = if remaining.is_empty() {
                        None
                    } else {
                        let (table, raw, size) = alloc_rule_table(&remaining);
                        inner.rule_tables.insert(raw.as_ptr() as usize, size);
                        Some(table)
                    };
                    iface_ref
                        .dynamic_rules()
                        .replace_option(prev_table, next_table)
                        .expect("single writer under DynamicPackages lock");
                    // On single-threaded stackless WASM no concurrent reader can hold `old_table`,
                    // so free it immediately. On multi-worker native builds, retain superseded
                    // tables in `inner.rule_tables` until `Registry::release` so lock-free readers
                    // in `read_dynamic_rules` never dereference a freed table.
                    #[cfg(stackless)]
                    {
                        let old_addr = old_table.addr().as_ptr() as usize;
                        if let Some(old_size) = inner.rule_tables.remove(&old_addr) {
                            let layout = std::alloc::Layout::from_size_align(old_size, 16)
                                .expect("rule table layout");
                            // SAFETY: single-threaded stackless build; `dynamic_rules` no longer points here.
                            unsafe { std::alloc::dealloc(old_addr as *mut u8, layout) };
                        }
                    }
                }
            }
        }

        let mut i = 0;
        while i < inner.programs.len() {
            if inner.programs[i].package_id == package_id {
                let entry = inner.programs.swap_remove(i);
                inner.rolled_back_programs.push(RolledBackProgram {
                    program: entry.program,
                    type_base: entry.type_base,
                    type_end: entry.type_end,
                    resources: entry.resources,
                });
            } else {
                i += 1;
            }
        }

        let mut si = 0;
        while si < inner.scions.len() {
            if inner.scions[si].package_id == package_id {
                let entry = inner.scions.swap_remove(si);
                inner.rolled_back_scions.push(entry);
            } else {
                si += 1;
            }
        }

        let has_hooks = !inner.class_hooks.is_empty();
        let has_programs = !inner.programs.is_empty()
            || !inner.rolled_back_programs.is_empty()
            || !inner.scions.is_empty()
            || !inner.rolled_back_scions.is_empty();
        // Store fast-path flags while holding the registry write lock so an
        // older snapshot can never overwrite a newer concurrent registration.
        self.has_dynamic_hooks.store(has_hooks, Ordering::Release);
        self.has_dynamic_programs
            .store(has_programs, Ordering::Release);
        self.virtual_cache_epoch.fetch_add(1, Ordering::AcqRel);
        drop(inner);
    }

    /// Reserves fresh, non-colliding `(package_id, type_tag_base, type_index_base, global_base)`
    /// ranges for a scion being grafted into `host`.
    ///
    /// Returns `None` if any ID/tag/type/global space is exhausted. Pending
    /// reservations are released via [`Self::release_uncommitted_scion_reservations`]
    /// if preparation or instantiation fails before commit, or promoted into
    /// registered entries under the same lock in [`Self::register_scion`].
    pub(crate) fn alloc_scion_ids(
        &self,
        host: &MaterializedProgram,
        own_tags: u32,
        type_count: u32,
        current_globals_len: u32,
        own_globals: u32,
    ) -> Option<(u32, u64, u32, u32)> {
        let mut inner = self.write();
        inner.index_host(host);
        if inner.next_global_slot < current_globals_len {
            inner.next_global_slot = current_globals_len;
        }

        // 1. Reserve a free `package_id` without letting high legacy IDs exhaust the cursor.
        let mut pkg_candidate = inner.next_package_id;
        while inner.packages.contains_key(&pkg_candidate)
            || inner.rolled_back_packages.contains_key(&pkg_candidate)
            || inner.reserved_package_ids.contains(&pkg_candidate)
        {
            pkg_candidate = pkg_candidate.checked_add(1)?;
        }
        let package_id = pkg_candidate;

        // 2. Reserve a contiguous `[tag_base..tag_end)` nominal tag range across both loaders
        //    in a single sorted-interval sweep (avoiding O(N^2) rescanning on contiguous runs).
        let mut tag_base = inner.next_type_tag;
        let tag_end = if own_tags > 0 {
            let mut occupied: Vec<(u64, u64)> = inner
                .classes
                .keys()
                .chain(inner.enums.keys())
                .chain(inner.interfaces.keys())
                .chain(inner.aliases.keys())
                .chain(inner.retained_class_tags.iter())
                .copied()
                .filter(|&t| t >= tag_base && t < u64::MAX)
                .map(|t| (t, t + 1))
                .chain(
                    inner
                        .reserved_tag_ranges
                        .iter()
                        .copied()
                        .chain(
                            inner
                                .scions
                                .iter()
                                .chain(inner.rolled_back_scions.iter())
                                .map(|e| (e.tag_base, e.tag_end)),
                        )
                        .filter(|&(b, e)| b < e && e > tag_base),
                )
                .collect();
            occupied.sort_unstable_by_key(|&(b, _)| b);
            for (b, e) in occupied {
                let end = tag_base.checked_add(u64::from(own_tags))?;
                if b >= end {
                    break;
                }
                if e > tag_base {
                    tag_base = e;
                }
            }
            tag_base.checked_add(u64::from(own_tags))?
        } else {
            tag_base
        };

        // 3. Reserve a contiguous `[type_base..type_end)` type-index range across both loaders.
        let mut type_base = inner.next_type_index;
        let type_end = if type_count > 0 {
            loop {
                let end = type_base.checked_add(type_count)?;
                let conflict_end = inner
                    .programs
                    .iter()
                    .map(|e| (e.type_base, e.type_end))
                    .chain(
                        inner
                            .rolled_back_programs
                            .iter()
                            .map(|e| (e.type_base, e.type_end)),
                    )
                    .chain(inner.scions.iter().map(|e| (e.type_base, e.type_end)))
                    .chain(
                        inner
                            .rolled_back_scions
                            .iter()
                            .map(|e| (e.type_base, e.type_end)),
                    )
                    .chain(inner.reserved_type_ranges.iter().copied())
                    .filter(|&(b, e)| b < e && type_base < e && b < end)
                    .map(|(_, e)| e)
                    .max();
                if let Some(next_start) = conflict_end {
                    type_base = next_start;
                } else {
                    break end;
                }
            }
        } else {
            type_base
        };

        // 4. Reserve `[global_base..global_base + own_globals)` without growing `Runtime::globals`.
        let (global_base, new_next_global, free_pos) = if own_globals == 0 {
            (inner.next_global_slot, inner.next_global_slot, None)
        } else if let Some(pos) = inner
            .free_global_ranges
            .iter()
            .position(|&(_, len)| len >= own_globals)
        {
            (
                inner.free_global_ranges[pos].0,
                inner.next_global_slot,
                Some(pos),
            )
        } else {
            let base = inner.next_global_slot;
            let next = base.checked_add(own_globals)?;
            (base, next, None)
        };

        // Commit all four reservations atomically (infallible past this point).
        inner.reserved_package_ids.insert(package_id);
        inner.next_package_id = package_id.saturating_add(1);
        if own_tags > 0 {
            inner.reserved_tag_ranges.push((tag_base, tag_end));
            inner.next_type_tag = tag_end;
        }
        if type_count > 0 {
            inner.reserved_type_ranges.push((type_base, type_end));
            inner.next_type_index = type_end;
        }
        if let Some(pos) = free_pos {
            let (base, len) = inner.free_global_ranges[pos];
            if len == own_globals {
                inner.free_global_ranges.remove(pos);
            } else {
                inner.free_global_ranges[pos] = (base + own_globals, len - own_globals);
            }
        } else {
            inner.next_global_slot = new_next_global;
        }
        if own_globals > 0
            && let Some(global_end) = global_base.checked_add(own_globals)
        {
            inner.reserved_global_ranges.push((global_base, global_end));
        }

        Some((package_id, tag_base, type_base, global_base))
    }

    /// Releases all pending reservations held by an uncommitted scion graft
    /// (package ID, nominal tag range, type-index range, and global slot range)
    /// while leaving monotonic allocation cursors intact.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn release_uncommitted_scion_reservations(
        &self,
        package_id: u32,
        tag_base: u64,
        own_tags: u32,
        type_base: u32,
        type_end: u32,
        global_base: u32,
        own_globals: u32,
    ) {
        let mut inner = self.write();
        if !inner.packages.contains_key(&package_id)
            && !inner.rolled_back_packages.contains_key(&package_id)
        {
            inner.reserved_package_ids.remove(&package_id);
        }
        if own_tags > 0
            && let Some(tag_end) = tag_base.checked_add(u64::from(own_tags))
            && let Some(pos) = inner
                .reserved_tag_ranges
                .iter()
                .position(|&r| r == (tag_base, tag_end))
        {
            inner.reserved_tag_ranges.swap_remove(pos);
        }
        if type_base < type_end
            && let Some(pos) = inner
                .reserved_type_ranges
                .iter()
                .position(|&r| r == (type_base, type_end))
        {
            inner.reserved_type_ranges.swap_remove(pos);
        }
        if own_globals > 0 {
            if let Some(global_end) = global_base.checked_add(own_globals)
                && let Some(pos) = inner
                    .reserved_global_ranges
                    .iter()
                    .position(|&r| r == (global_base, global_end))
            {
                inner.reserved_global_ranges.swap_remove(pos);
            }
            inner.free_global_ranges.push((global_base, own_globals));
            inner.free_global_ranges.sort_unstable_by_key(|&(b, _)| b);
            let mut merged: Vec<(u32, u32)> = Vec::with_capacity(inner.free_global_ranges.len());
            for (b, len) in inner.free_global_ranges.drain(..) {
                if let Some(last) = merged.last_mut()
                    && last.0.checked_add(last.1) == Some(b)
                {
                    last.1 = last.1.checked_add(len).expect("global range overflow");
                } else {
                    merged.push((b, len));
                }
            }
            while let Some(&(b, len)) = merged.last() {
                if b.checked_add(len) == Some(inner.next_global_slot) {
                    inner.next_global_slot = b;
                    merged.pop();
                } else {
                    break;
                }
            }
            inner.free_global_ranges = merged;
        }
    }

    /// Registers a grafted scion's arena, packages, class hooks, type templates,
    /// and foreign-interface `impl_rules` (CAS-appended onto `dynamic_rules`).
    pub(crate) fn register_scion(&self, host: &MaterializedProgram, params: RegisterScionParams) {
        let mut inner = self.write();
        inner.index_host(host);

        let mut rollback = params.staged.then(PackageRollback::default);
        let mut had_appended_rules = false;

        let arena_ref = unsafe { params.arena.as_ref() };
        let data_range = arena_ref.sections().data.range_in(params.arena);

        for &pkg_ptr in &params.packages {
            let pkg = unsafe { pkg_ptr.as_ref() };
            let classes = unsafe { pkg.classes.as_slice_unchecked() };
            for MapEntry { value: cls_ptr, .. } in classes {
                let cls_ref = unsafe { cls_ptr.as_ref() };
                let tag = cls_ref.type_tag().raw();
                inner.classes.insert(tag, *cls_ptr);
                let hooks = ClassHooks::from_class(cls_ref);
                if !hooks.is_empty() {
                    inner.class_hooks.insert(tag, hooks);
                }
                if let Some(rb) = rollback.as_mut() {
                    rb.classes.push(tag);
                }
            }
            for MapEntry { value: en_ptr, .. } in unsafe { pkg.enums.as_slice_unchecked() } {
                let tag = unsafe { en_ptr.as_ref() }.type_tag().raw();
                inner.enums.insert(tag, *en_ptr);
                if let Some(rb) = rollback.as_mut() {
                    rb.enums.push(tag);
                }
            }
            for MapEntry { value: if_ptr, .. } in unsafe { pkg.interfaces.as_slice_unchecked() } {
                let tag = unsafe { if_ptr.as_ref() }.type_tag().raw();
                inner.interfaces.insert(tag, *if_ptr);
                if let Some(rb) = rollback.as_mut() {
                    rb.interfaces.push(tag);
                }
            }
            for MapEntry {
                value: alias_ptr, ..
            } in unsafe { pkg.type_aliases.as_slice_unchecked() }
            {
                let tag = unsafe { alias_ptr.as_ref() }.type_tag.raw();
                inner.aliases.insert(tag, *alias_ptr);
                if let Some(rb) = rollback.as_mut() {
                    rb.aliases.push(tag);
                }
            }

            // Any `impl_rules` entry whose target `InterfaceObject` lives
            // outside this scion's arena is a foreign interface: CAS-append the
            // new rules onto `iface.dynamic_rules()`.
            for MapEntry {
                key: iface_ptr,
                value: rules_list,
            } in unsafe { pkg.impl_rules.as_slice_unchecked() }
            {
                let iface_addr = iface_ptr.addr().as_ptr().addr();
                if data_range.contains(&iface_addr) {
                    continue;
                }
                let slice = unsafe { rules_list.as_slice_unchecked() };
                if slice.is_empty() {
                    continue;
                }
                let new_rule_ptrs: Vec<ThinPtr<ImplRuleObject>> = slice
                    .iter()
                    .map(|rule| unsafe {
                        ThinPtr::<ImplRuleObject>::from_addr(NonNull::from(rule).cast())
                    })
                    .collect();
                if let Some(rb) = rollback.as_mut() {
                    rb.appended_rules.push((*iface_ptr, new_rule_ptrs.clone()));
                }
                let iface_ref = unsafe { iface_ptr.as_ref() };
                let prev_table = iface_ref.dynamic_rules().load();
                let mut all: Vec<ThinPtr<ImplRuleObject>> = match prev_table {
                    Some(table) => unsafe { table.as_ref() }.rules().to_vec(),
                    None => Vec::new(),
                };
                all.extend(new_rule_ptrs);
                let (table, raw, size) = alloc_rule_table(&all);
                inner.rule_tables.insert(raw.as_ptr() as usize, size);
                iface_ref
                    .dynamic_rules()
                    .replace(prev_table, table)
                    .expect("single writer under DynamicPackages lock");
                // On single-threaded stackless WASM free superseded rule tables immediately;
                // on multi-worker native builds retain them in `inner.rule_tables` until
                // `Registry::release` so lock-free readers in `read_dynamic_rules` cannot race.
                #[cfg(stackless)]
                if let Some(old) = prev_table {
                    let old_addr = old.addr().as_ptr() as usize;
                    if let Some(old_size) = inner.rule_tables.remove(&old_addr) {
                        let layout = std::alloc::Layout::from_size_align(old_size, 16)
                            .expect("rule table layout");
                        // SAFETY: single-threaded stackless build; atomic swap already published.
                        unsafe { std::alloc::dealloc(old_addr as *mut u8, layout) };
                    }
                }
                had_appended_rules = true;
            }
        }

        if let Some(&root_pkg) = params.packages.first() {
            debug_assert!(
                !inner.packages.contains_key(&params.package_id),
                "scion package id {} collides with an existing package",
                params.package_id
            );
            inner.reserved_package_ids.insert(params.package_id);
            inner.packages.insert(params.package_id, root_pkg);
            if !params.staged {
                inner.loaded.push((params.package_id, root_pkg));
            } else if let Some(rb) = rollback.as_mut() {
                rb.packages.push(params.package_id);
            }
        }
        if let Some(rb) = rollback {
            inner.pending_rollbacks.insert(params.package_id, rb);
        }

        // Promote pending type/tag/global reservations into the registered tables
        // under this same write lock so no window exists where neither protects them.
        let tag_end = params
            .tag_base
            .checked_add(u64::from(params.own_tags))
            .unwrap_or(params.tag_base);
        if params.own_tags > 0
            && let Some(pos) = inner
                .reserved_tag_ranges
                .iter()
                .position(|&r| r == (params.tag_base, tag_end))
        {
            inner.reserved_tag_ranges.swap_remove(pos);
        }
        if params.type_base < params.type_end
            && let Some(pos) = inner
                .reserved_type_ranges
                .iter()
                .position(|&r| r == (params.type_base, params.type_end))
        {
            inner.reserved_type_ranges.swap_remove(pos);
        }
        let global_end = params
            .global_base
            .checked_add(params.own_globals)
            .unwrap_or(params.global_base);
        if params.own_globals > 0
            && let Some(pos) = inner
                .reserved_global_ranges
                .iter()
                .position(|&r| r == (params.global_base, global_end))
        {
            inner.reserved_global_ranges.swap_remove(pos);
        }

        let package_addrs: Box<[usize]> = params
            .packages
            .iter()
            .map(|p| p.addr().as_ptr() as usize)
            .collect::<Vec<_>>()
            .into_boxed_slice();
        inner.scions.push(ScionArenaEntry {
            package_id: params.package_id,
            arena: params.arena,
            packages: package_addrs,
            tag_base: params.tag_base,
            tag_end,
            type_base: params.type_base,
            type_end: params.type_end,
            global_base: params.global_base,
            global_end,
            type_templates: params.type_templates,
            interface_assoc_names: params.interface_assoc_names,
            interface_requires: params.interface_requires,
            diagnostics: params.diagnostics,
            resources: params.resources,
        });

        let has_hooks = !inner.class_hooks.is_empty();
        // Store fast-path flags while holding the registry write lock so an
        // older hookless snapshot can never overwrite a newer concurrent hook.
        self.has_dynamic_hooks.store(has_hooks, Ordering::Release);
        self.has_dynamic_programs.store(true, Ordering::Release);
        if had_appended_rules {
            self.virtual_cache_epoch.fetch_add(1, Ordering::AcqRel);
        }
        drop(inner);
    }

    /// A dynamically loaded (published) package by runtime id.
    pub fn package(&self, id: u32) -> Option<ThinPtr<PackageObject>> {
        let inner = self.read();
        inner
            .loaded
            .iter()
            .find(|(pid, _)| *pid == id)
            .map(|(_, p)| *p)
    }

    /// Resolves a package by its runtime id across both host packages (honoring
    /// any explicit `host_keys.packages` runtime-id mapping) and dynamically
    /// registered packages (including staged packages currently running `$init`
    /// and rolled-back packages whose escaped callables may still run, while
    /// [`Self::package`] and [`Self::loaded_packages`] remain published-only).
    pub(crate) fn package_by_runtime_id(
        &self,
        id: u32,
        host_packages: &[ThinPtr<PackageObject>],
    ) -> Option<ThinPtr<PackageObject>> {
        let inner = self.read();
        let dyn_pkg = || {
            inner
                .packages
                .get(&id)
                .or_else(|| inner.rolled_back_packages.get(&id))
                .copied()
        };
        if inner.indexed_host {
            return dyn_pkg();
        }
        if let Some(keys) = &inner.host_keys {
            if let Some(idx) = keys.packages.iter().position(|&pid| pid == id) {
                return host_packages.get(idx).copied();
            }
            return dyn_pkg();
        }
        host_packages.get(id as usize).copied().or_else(dyn_pkg)
    }

    /// Inverse of [`Self::package_by_runtime_id`]: returns the runtime id of a
    /// live `PackageObject` (static host or dynamically grafted).
    pub(crate) fn runtime_id_of_package(
        &self,
        pkg: ThinPtr<PackageObject>,
        host_packages: &[ThinPtr<PackageObject>],
    ) -> Option<u32> {
        let inner = self.read();
        let dyn_id = || {
            inner
                .packages
                .iter()
                .chain(inner.rolled_back_packages.iter())
                .find_map(|(&id, &p)| (p == pkg).then_some(id))
        };
        if inner.indexed_host {
            return dyn_id();
        }
        if let Some(idx) = host_packages.iter().position(|&p| p == pkg) {
            if let Some(keys) = &inner.host_keys {
                return keys.packages.get(idx).copied().or_else(dyn_id);
            }
            return u32::try_from(idx).ok();
        }
        dyn_id()
    }

    /// The dynamically loaded packages, in load order, with their runtime ids.
    pub fn loaded_packages(&self) -> Vec<(u32, ThinPtr<PackageObject>)> {
        self.read().loaded.clone()
    }

    /// Compiler diagnostics (warnings / infos) captured when a dynamically
    /// grafted package was compiled, or empty for static / diagnostic-free
    /// packages.
    pub(crate) fn package_diagnostics(
        &self,
        pkg: ThinPtr<PackageObject>,
    ) -> Vec<crate::runtime_compile::CompileDiagnostic> {
        if !self.has_dynamic_programs.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let key = pkg.addr().as_ptr() as usize;
        let inner = self.read();
        for entry in inner.scions.iter().chain(inner.rolled_back_scions.iter()) {
            if entry.packages.contains(&key) {
                return entry.diagnostics.to_vec();
            }
        }
        Vec::new()
    }

    /// The dynamically loaded programs, for reflection over their
    /// declarations.
    pub fn for_each_program(&self, mut f: impl FnMut(&MaterializedProgram)) {
        let inner = self.read();
        for entry in &inner.programs {
            f(&entry.program);
        }
    }

    pub(crate) unsafe fn release(&self) {
        let mut inner = self.write();
        for entry in inner.programs.drain(..) {
            unsafe { entry.program.release_boxed() };
            drop(entry.resources);
        }
        for entry in inner.rolled_back_programs.drain(..) {
            unsafe { entry.program.release_boxed() };
            drop(entry.resources);
        }
        for entry in inner.scions.drain(..) {
            unsafe { PackageArena::release(entry.arena) };
            drop(entry.resources);
        }
        for entry in inner.rolled_back_scions.drain(..) {
            unsafe { PackageArena::release(entry.arena) };
            drop(entry.resources);
        }
        inner.pending_rollbacks.clear();
        inner.rolled_back_packages.clear();
        inner.rolled_back_surfaces.clear();
        inner.surfaces.clear();
        for (addr, size) in inner.rule_tables.drain() {
            let layout = std::alloc::Layout::from_size_align(size, 16).expect("rule table layout");
            unsafe { std::alloc::dealloc(addr as *mut u8, layout) };
        }
    }
}

impl Inner {
    fn index_host(&mut self, host: &MaterializedProgram) {
        if self.indexed_host {
            return;
        }
        self.indexed_host = true;
        let keys = self.host_keys.take();
        for (i, &pkg) in host.packages().iter().enumerate() {
            let id = keys
                .as_ref()
                .and_then(|k| k.packages.get(i).copied())
                .unwrap_or_else(|| u32::try_from(i).expect("package count fits in u32"));
            self.packages.insert(id, pkg);
        }
        for &cls in host.classes() {
            self.classes
                .insert(unsafe { cls.as_ref() }.type_tag().raw(), cls);
        }
        for &en in host.enums() {
            self.enums
                .insert(unsafe { en.as_ref() }.type_tag().raw(), en);
        }
        for &iface in host.interfaces() {
            self.interfaces
                .insert(unsafe { iface.as_ref() }.type_tag().raw(), iface);
        }
        for &alias in host.type_aliases() {
            self.aliases
                .insert(unsafe { alias.as_ref() }.type_tag.raw(), alias);
        }
        let max_tag = self
            .classes
            .keys()
            .chain(self.enums.keys())
            .chain(self.interfaces.keys())
            .chain(self.aliases.keys())
            .copied()
            .max()
            .unwrap_or(100);
        self.next_type_tag = self.next_type_tag.max(max_tag.saturating_add(1));
        let max_pkg_id = self.packages.keys().copied().max().unwrap_or(0);
        self.next_package_id = self.next_package_id.max(max_pkg_id.saturating_add(1));
        let host_types = u32::try_from(host.types().len()).expect("host type count fits u32");
        self.next_type_index = self.next_type_index.max(host_types);
        if let Some(keys) = keys {
            for (fi, key) in keys.functions.iter().enumerate() {
                if let (Some(key), Some(&f)) = (key, host.functions().get(fi)) {
                    self.functions.entry(*key).or_insert(f);
                }
            }
            for rules in &keys.impl_rules {
                self.rules.extend(rules.iter().copied());
            }
        }
    }

    fn binding(
        &self,
        meta: &StaticProgramMetadata,
        keys: &StaticLinkKeys,
    ) -> Result<Binding, LoadError> {
        if keys.packages.len() != meta.packages.len() {
            return Err(LoadError::BadLinkKeys("package count"));
        }
        if !keys.functions.is_empty() && keys.functions.len() != meta.functions.len() {
            return Err(LoadError::BadLinkKeys("function count"));
        }
        let mut binding = Binding::none(meta);
        binding.well_known = false;
        for (pi, &id) in keys.packages.iter().enumerate() {
            if keys.defines.contains(&id) {
                if self.packages.contains_key(&id)
                    || self.rolled_back_packages.contains_key(&id)
                    || self.reserved_package_ids.contains(&id)
                {
                    return Err(LoadError::DuplicatePackage(id));
                }
            } else {
                let pkg = self
                    .packages
                    .get(&id)
                    .copied()
                    .ok_or(LoadError::MissingPackage(id))?;
                binding.packages[pi] = Some(pkg);
            }
        }
        let tag_reserved_by_scion = |tag: u64| -> bool {
            self.reserved_tag_ranges
                .iter()
                .any(|&(b, e)| tag >= b && tag < e)
                || self
                    .rolled_back_scions
                    .iter()
                    .any(|e| e.tag_base < e.tag_end && tag >= e.tag_base && tag < e.tag_end)
        };
        for (ci, cls) in meta.classes.iter().enumerate() {
            if self.retained_class_tags.contains(&cls.type_tag) {
                return Err(LoadError::RetainedClassTagReuse(cls.type_tag));
            }
            if let Some(existing) = self.classes.get(&cls.type_tag).copied() {
                // SAFETY: `existing` is a live `ClassObject` registered in
                // the host or dynamic arena for the lifetime of the runtime.
                let existing_ref = unsafe { existing.as_ref() };
                let existing_fields = existing_ref.fields();
                if *existing_ref.type_args() != cls.type_args
                    || existing_fields.len() != cls.fields.len()
                    || existing_fields
                        .iter()
                        .zip(&cls.fields)
                        .any(|(host_f, mod_f)| &*host_f.name != mod_f.name.as_str())
                {
                    return Err(LoadError::ClassLayoutMismatch(cls.name.clone()));
                }
                binding.classes[ci] = Some(existing);
            } else if tag_reserved_by_scion(cls.type_tag)
                || self.enums.contains_key(&cls.type_tag)
                || self.interfaces.contains_key(&cls.type_tag)
                || self.aliases.contains_key(&cls.type_tag)
            {
                return Err(LoadError::RetainedClassTagReuse(cls.type_tag));
            }
        }
        for (ei, en) in meta.enums.iter().enumerate() {
            if let Some(existing) = self.enums.get(&en.type_tag).copied() {
                binding.enums[ei] = Some(existing);
            } else if self.retained_class_tags.contains(&en.type_tag)
                || tag_reserved_by_scion(en.type_tag)
                || self.classes.contains_key(&en.type_tag)
                || self.interfaces.contains_key(&en.type_tag)
                || self.aliases.contains_key(&en.type_tag)
            {
                return Err(LoadError::RetainedClassTagReuse(en.type_tag));
            }
        }
        for (ii, iface) in meta.interfaces.iter().enumerate() {
            if let Some(existing) = self.interfaces.get(&iface.type_tag).copied() {
                binding.interfaces[ii] = Some(existing);
            } else if self.retained_class_tags.contains(&iface.type_tag)
                || tag_reserved_by_scion(iface.type_tag)
                || self.classes.contains_key(&iface.type_tag)
                || self.enums.contains_key(&iface.type_tag)
                || self.aliases.contains_key(&iface.type_tag)
            {
                return Err(LoadError::RetainedClassTagReuse(iface.type_tag));
            }
            let rule_keys = keys.impl_rules.get(ii);
            for (ri, new) in binding.new_rules[ii].iter_mut().enumerate() {
                if let Some(key) = rule_keys.and_then(|r| r.get(ri)) {
                    *new = !self.rules.contains(key);
                }
            }
        }
        for (ai, alias) in meta.type_aliases.iter().enumerate() {
            if let Some(existing) = self.aliases.get(&alias.type_tag).copied() {
                binding.aliases[ai] = Some(existing);
            } else if self.retained_class_tags.contains(&alias.type_tag)
                || tag_reserved_by_scion(alias.type_tag)
                || self.classes.contains_key(&alias.type_tag)
                || self.enums.contains_key(&alias.type_tag)
                || self.interfaces.contains_key(&alias.type_tag)
            {
                return Err(LoadError::RetainedClassTagReuse(alias.type_tag));
            }
        }
        for (fi, key) in keys.functions.iter().enumerate() {
            if let Some(key) = key {
                binding.functions[fi] = self.functions.get(key).copied();
            }
        }
        Ok(binding)
    }
}

/// Registers a dynamically loaded program module with the running program
/// and returns its package. Its `$init` has not run.
///
/// Grows the runtime's global slots when the module uses slots past the
/// current end, refreshes `worker`'s cached global pointer, and invalidates
/// `worker`'s virtual-call cache whenever dynamic impl rules are appended.
///
/// # Safety
///
/// The module's code, tables, and function pointers must stay valid for the
/// life of the runtime, `tables` must be the module's writable runtime
/// tables, and no other thread may run compiled code or a collection during
/// the call.
pub unsafe fn register_dynamic_program(
    worker: &mut OSWorker,
    module: DynamicModule<'_>,
) -> Result<LoadedPackage, LoadError> {
    unsafe { register_dynamic_program_with_publish(worker, module, true) }
}

/// Like [`register_dynamic_program`], but lets callers defer publishing the
/// package into `DynamicPackages::loaded_packages()` until `$init` succeeds
/// (via `DynamicPackages::publish_package`, or rollback via
/// `DynamicPackages::rollback_package` if `$init` fails).
///
/// # Safety
/// Same requirements as [`register_dynamic_program`].
pub unsafe fn register_dynamic_program_with_publish(
    worker: &mut OSWorker,
    module: DynamicModule<'_>,
    publish_immediately: bool,
) -> Result<LoadedPackage, LoadError> {
    let host = crate::reflect::program_of(worker).ok_or(LoadError::NoHostProgram)?;
    let meta: StaticProgramMetadata =
        borsh::from_slice(module.meta_bytes).map_err(|e| LoadError::BadMetadata(e.to_string()))?;
    if !module.keys.defines.contains(&module.package_id) {
        return Err(LoadError::PackageNotDefined(module.package_id));
    }

    let mut inner = host.dynamic.write();
    inner.index_host(host);
    let binding = inner.binding(&meta, module.keys)?;

    let scion_owns_global = |slot: u32| -> bool {
        inner
            .reserved_global_ranges
            .iter()
            .any(|&(b, e)| slot >= b && slot < e)
            || inner
                .scions
                .iter()
                .chain(inner.rolled_back_scions.iter())
                .any(|e| {
                    e.global_base < e.global_end && slot >= e.global_base && slot < e.global_end
                })
    };
    for g in &meta.globals {
        if binding
            .packages
            .get(g.pkg_idx as usize)
            .is_some_and(Option::is_none)
            && scion_owns_global(g.slot)
        {
            return Err(LoadError::GlobalSlotOverlap(g.slot));
        }
    }

    let type_base = module.keys.type_index_base;
    let type_end = type_base
        .checked_add(u32::try_from(meta.types.len()).expect("type count fits in u32"))
        .expect("type index space overflow");
    if !meta.types.is_empty() {
        let host_types = u32::try_from(host.types().len()).expect("type count fits in u32");
        let overlaps = type_base < host_types
            || inner.programs.iter().any(|e| {
                e.type_base < e.type_end && type_base < e.type_end && e.type_base < type_end
            })
            || inner.rolled_back_programs.iter().any(|e| {
                e.type_base < e.type_end && type_base < e.type_end && e.type_base < type_end
            })
            || inner.scions.iter().any(|e| {
                e.type_base < e.type_end && type_base < e.type_end && e.type_base < type_end
            })
            || inner.rolled_back_scions.iter().any(|e| {
                e.type_base < e.type_end && type_base < e.type_end && e.type_base < type_end
            })
            || inner
                .reserved_type_ranges
                .iter()
                .any(|&(b, e)| b < e && type_base < e && b < type_end);
        if overlaps {
            return Err(LoadError::TypeIndexOverlap {
                base: type_base,
                end: type_end,
            });
        }
    }

    // SAFETY: the caller's contract.
    let BoundMaterialization {
        mut program,
        appended_rules,
    } = unsafe { materialize_bound(&meta, module.fn_ptrs, module.tables, &binding) };

    // Record every created declaration under its identity.
    let mut rollback = (!publish_immediately).then(PackageRollback::default);
    for (ci, cls) in program.classes().iter().enumerate() {
        if binding.classes[ci].is_none() {
            let cls_ref = unsafe { cls.as_ref() };
            let tag = cls_ref.type_tag().raw();
            inner.classes.insert(tag, *cls);
            if let Some(rb) = rollback.as_mut() {
                rb.classes.push(tag);
            }
            let hooks = ClassHooks::from_class(cls_ref);
            if !hooks.is_empty() {
                inner.class_hooks.insert(tag, hooks);
            }
        }
    }
    for (ei, en) in program.enums().iter().enumerate() {
        if binding.enums[ei].is_none() {
            let tag = unsafe { en.as_ref() }.type_tag().raw();
            inner.enums.insert(tag, *en);
            if let Some(rb) = rollback.as_mut() {
                rb.enums.push(tag);
            }
        }
    }
    for (ii, iface) in program.interfaces().iter().enumerate() {
        if binding.interfaces[ii].is_none() {
            let tag = unsafe { iface.as_ref() }.type_tag().raw();
            inner.interfaces.insert(tag, *iface);
            if let Some(rb) = rollback.as_mut() {
                rb.interfaces.push(tag);
            }
        }
        if let Some(rule_keys) = module.keys.impl_rules.get(ii) {
            for (ri, key) in rule_keys.iter().enumerate() {
                if binding.new_rules[ii].get(ri).copied().unwrap_or(false)
                    && inner.rules.insert(*key)
                    && let Some(rb) = rollback.as_mut()
                {
                    rb.rules.push(*key);
                }
            }
        }
    }
    for (ai, alias) in program.type_aliases().iter().enumerate() {
        if binding.aliases[ai].is_none() {
            let tag = unsafe { alias.as_ref() }.type_tag.raw();
            inner.aliases.insert(tag, *alias);
            if let Some(rb) = rollback.as_mut() {
                rb.aliases.push(tag);
            }
        }
    }
    for (fi, key) in module.keys.functions.iter().enumerate() {
        if let Some(key) = key
            && binding.functions[fi].is_none()
        {
            inner.functions.insert(*key, program.functions()[fi]);
            if let Some(rb) = rollback.as_mut() {
                rb.functions.push(*key);
            }
        }
    }
    for (pi, &id) in module.keys.packages.iter().enumerate() {
        if binding.packages[pi].is_none() {
            let pkg = program.packages()[pi];
            // Record the legacy ID in `reserved_package_ids` without advancing
            // `next_package_id`, so arbitrary high legacy IDs (e.g. `u32::MAX`)
            // cannot exhaust the Scion allocation cursor.
            inner.reserved_package_ids.insert(id);
            inner.packages.insert(id, pkg);
            if publish_immediately {
                inner.loaded.push((id, pkg));
            } else if let Some(rb) = rollback.as_mut() {
                rb.packages.push(id);
            }
        }
    }

    // Append new rules of existing interfaces to their dynamic rules.
    let had_appended_rules = !appended_rules.is_empty();
    for (iface, rules) in appended_rules {
        if let Some(rb) = rollback.as_mut() {
            rb.appended_rules.push((iface, rules.clone()));
        }
        let iface_ref = unsafe { iface.as_ref() };
        let prev_table = iface_ref.dynamic_rules().load();
        let mut all: Vec<ThinPtr<ImplRuleObject>> = match prev_table {
            Some(table) => unsafe { table.as_ref() }.rules().to_vec(),
            None => Vec::new(),
        };
        all.extend(rules);
        let (table, raw, size) = alloc_rule_table(&all);
        inner.rule_tables.insert(raw.as_ptr() as usize, size);
        iface_ref
            .dynamic_rules()
            .replace(prev_table, table)
            .expect("single writer under DynamicPackages lock");

        // Free superseded dynamic rule tables immediately on single-threaded
        // stackless WASM; on multi-worker native builds retain them in
        // `inner.rule_tables` until `Registry::release` so lock-free readers in
        // `read_dynamic_rules` cannot race with deallocation.
        #[cfg(stackless)]
        if let Some(old) = prev_table {
            let old_addr = old.addr().as_ptr() as usize;
            if let Some(old_size) = inner.rule_tables.remove(&old_addr) {
                let layout =
                    std::alloc::Layout::from_size_align(old_size, 16).expect("rule table layout");
                // SAFETY: single-threaded stackless build; atomic swap already published.
                unsafe { std::alloc::dealloc(old_addr as *mut u8, layout) };
            }
        }
    }

    // Attach the compile surface.
    let package = inner
        .packages
        .get(&module.package_id)
        .copied()
        .ok_or(LoadError::PackageNotDefined(module.package_id))?;
    if let Some(bytes) = module.surface {
        let ptr = NonNull::new(bytes.as_ptr().cast_mut()).expect("boxed slice is non-null");
        let surface = unsafe { PackageSurface::from_raw_parts(ptr, bytes.len()) };
        inner.surfaces.insert(module.package_id, bytes);
        // SAFETY: the package was created by this load and nothing else
        // refers to it yet.
        unsafe {
            (*package.addr().cast::<PackageObject>().as_ptr()).surface =
                bex2_heap_types::ArenaOption::Some(surface);
        };
    }

    if let Some(rb) = rollback {
        inner.pending_rollbacks.insert(module.package_id, rb);
    }

    // Claim any newly defined legacy global slots so subsequent Scion grafts
    // cannot allocate them from `free_global_ranges` or `next_global_slot`.
    for g in &meta.globals {
        if binding
            .packages
            .get(g.pkg_idx as usize)
            .is_some_and(Option::is_none)
        {
            remove_range_from_free_globals(
                &mut inner.free_global_ranges,
                g.slot,
                g.slot.saturating_add(1),
            );
            inner.next_global_slot = inner.next_global_slot.max(g.slot.saturating_add(1));
        }
    }
    let cur_globals_len = u32::try_from(worker.runtime().globals_len()).unwrap_or(u32::MAX);
    if module.globals_end > cur_globals_len {
        remove_range_from_free_globals(
            &mut inner.free_global_ranges,
            cur_globals_len,
            module.globals_end,
        );
    }
    inner.next_global_slot = inner.next_global_slot.max(module.globals_end);

    program.set_root_package(package);
    let has_hooks = !inner.class_hooks.is_empty();
    inner.programs.push(ProgramEntry {
        package_id: module.package_id,
        program: Box::new(program),
        type_base,
        type_end,
        resources: None,
    });
    // Store fast-path flags while holding the registry write lock so an older
    // snapshot can never overwrite a newer concurrent registration.
    if has_hooks {
        host.dynamic_packages()
            .has_dynamic_hooks
            .store(true, Ordering::Release);
    }
    host.dynamic_packages()
        .has_dynamic_programs
        .store(true, Ordering::Release);
    drop(inner);

    if had_appended_rules {
        // Invalidate per-worker virtual-call caches so newly loaded impl rules
        // are observed immediately on all workers.
        host.dynamic_packages()
            .virtual_cache_epoch
            .fetch_add(1, Ordering::AcqRel);
        worker.ext.virtual_cache.clear();
    }

    let globals_end = module.globals_end as usize;
    if globals_end > worker.runtime().globals_raw_parts().1 {
        // SAFETY: the caller excludes other running code and collections.
        unsafe { worker.runtime().grow_globals(globals_end) };
        worker.refresh_globals();
    }

    Ok(LoadedPackage { package })
}

fn remove_range_from_free_globals(free: &mut Vec<(u32, u32)>, start: u32, end: u32) {
    if start >= end || free.is_empty() {
        return;
    }
    let mut updated = Vec::with_capacity(free.len());
    for (b, len) in free.drain(..) {
        let Some(e) = b.checked_add(len) else {
            updated.push((b, len));
            continue;
        };
        if e <= start || b >= end {
            updated.push((b, len));
            continue;
        }
        if b < start {
            updated.push((b, start - b));
        }
        if e > end {
            updated.push((end, e - end));
        }
    }
    *free = updated;
}

fn alloc_rule_table(
    rules: &[ThinPtr<ImplRuleObject>],
) -> (ThinPtr<ImplRuleTableObject>, NonNull<u8>, usize) {
    let size = impl_rule_table_alloc_size(rules.len());
    let layout = std::alloc::Layout::from_size_align(size, 16).expect("rule table layout");
    // SAFETY: the layout has a non-zero size.
    let raw = NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })
        .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
    let len = std::num::NonZeroU32::new(u32::try_from(rules.len()).expect("rule count fits"))
        .expect("an appended rule table is not empty");
    #[allow(clippy::ptr_as_ptr)]
    let prefix = std::ptr::slice_from_raw_parts_mut(raw.as_ptr().cast::<TombstoneObject>(), 0)
        as *mut ImplRuleTableObject;
    unsafe {
        write_header(raw.as_ptr(), ObjectLayout::ImplRuleTable);
        (&raw mut (*prefix).len).write(len);
        let first = (&raw mut (*prefix).rules).cast::<ThinPtr<ImplRuleObject>>();
        for (i, rule) in rules.iter().enumerate() {
            first.add(i).write(*rule);
        }
    }
    let table = unsafe { ThinPtr::from_addr(raw.cast()) };
    (table, raw, size)
}

fn ty_template_mentions_any_tag(ty: &TyTemplate<TypeHead>, tags: &HashSet<u64>) -> bool {
    if tags.is_empty() {
        return false;
    }
    match ty {
        TyTemplate::Class(head, args) => {
            tags.contains(&head.type_tag().raw())
                || args.iter().any(|a| ty_template_mentions_any_tag(a, tags))
        }
        TyTemplate::Enum(head) | TyTemplate::EnumVariant(head, _) | TyTemplate::TypeAlias(head) => {
            tags.contains(&head.type_tag().raw())
        }
        TyTemplate::Interface(head, args, assoc) => {
            tags.contains(&head.type_tag().raw())
                || args.iter().any(|a| ty_template_mentions_any_tag(a, tags))
                || assoc
                    .iter()
                    .any(|(_, t)| ty_template_mentions_any_tag(t, tags))
        }
        TyTemplate::List(inner) => ty_template_mentions_any_tag(inner, tags),
        TyTemplate::Map { key, value } => {
            ty_template_mentions_any_tag(key, tags) || ty_template_mentions_any_tag(value, tags)
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().any(|e| ty_template_mentions_any_tag(e, tags))
        }
        TyTemplate::Function { params, ret, .. } => {
            params
                .iter()
                .any(|p| ty_template_mentions_any_tag(&p.ty, tags))
                || ty_template_mentions_any_tag(ret, tags)
        }
        TyTemplate::Future(ok, err) => {
            ty_template_mentions_any_tag(ok, tags) || ty_template_mentions_any_tag(err, tags)
        }
        _ => false,
    }
}

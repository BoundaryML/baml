//! Packages loaded at run time (`reflect.Package.compile`).
//!
//! [`crate::graft`] places a compiled [`bex2_abi::Scion`] in an arena of its own
//! and registers it here. References to packages that are already loaded are
//! resolved to their live objects before that, so a class, function, or
//! interface has one object however many packages use it.
//!
//! The registry lives in the host program's [`MaterializedProgram`], the one
//! the runtime's `static_program` points at. Every lookup that used to stop at
//! the host program (`class_hooks`, `type_template`, `interface_assoc_names`,
//! `interface_requires`, packages by id) falls back to it.

use std::{
    any::Any,
    collections::HashMap,
    ptr::NonNull,
    sync::{
        OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use baml_type::{Name, TyTemplate, TyTemplateInterface};
use bex2_heap::{IMPL_RULE_TABLE_RULES_OFFSET, impl_rule_table_alloc_size};
use bex2_heap_types::{
    ImplRuleObject, ImplRuleTableObject, InterfaceObject, MapEntry, ObjectLayout, PackageArena,
    PackageObject, ThinPtr, TypeHead, TypeTag, write_header,
};

use crate::static_materialize::{ClassHooks, MaterializedProgram};

/// A grafted [`bex2_abi::Scion`]. It is kept until [`Registry::release`], also
/// when its `$init` failed, because objects from that `$init` can still be
/// alive.
pub(crate) struct ScionEntry {
    pub package_id: u32,
    pub package: ThinPtr<PackageObject>,
    pub arena: ThinPtr<PackageArena>,
    pub type_base: u32,
    pub type_end: u32,
    pub type_templates: Box<[Option<TyTemplate<TypeHead>>]>,
    pub diagnostics: Box<[crate::runtime_compile::CompileDiagnostic]>,
    /// Keeps the package's code loaded.
    pub resources: Option<Box<dyn Any + Send + Sync>>,
}

/// The first package id, type tag, type index and global slot of a scion.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScionIds {
    pub package_id: u32,
    pub tag_base: u64,
    pub type_base: u32,
    pub global_base: u32,
}

#[derive(Default)]
struct Inner {
    /// The next unallocated ids, `None` before the first graft. They only grow:
    /// ids of a graft that fails are not used again, so an id names one thing
    /// for as long as the program lives.
    next: Option<ScionIds>,
    class_hooks: HashMap<u64, ClassHooks>,
    /// Associated-type names of dynamic interfaces, by address.
    interface_assoc_names: HashMap<usize, Box<[Name]>>,
    /// `requires` edges of dynamic interfaces, by address.
    interface_requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>>,
    /// Rule tables installed as `dynamic_rules`: address and byte size. A
    /// replaced table stays, because a reader on another thread may hold it.
    rule_tables: HashMap<NonNull<u8>, usize>,
    /// Every registered scion, in package id order, which is also type index
    /// order.
    scions: Vec<ScionEntry>,
    /// The published packages, in load order.
    loaded: Vec<(u32, ThinPtr<PackageObject>)>,
}

impl Inner {
    /// Appends `rules` to the dynamic rules of `iface`, in place while its
    /// table has room. Readers on other threads take no lock: they see the
    /// rules up to the length they loaded, or a replaced table, which stays.
    fn append_rules(&mut self, iface: ThinPtr<InterfaceObject>, rules: &[ThinPtr<ImplRuleObject>]) {
        let slot = unsafe { iface.as_ref() }.dynamic_rules();
        let old = slot.load();
        let present = old.map_or(&[][..], |table| unsafe { table.as_ref() }.rules());
        let len = present.len() + rules.len();
        let count = u32::try_from(len).expect("rule count fits");
        if let Some(table) = old
            && impl_rule_table_alloc_size(len) <= self.rule_tables[&table.addr().cast()]
        {
            unsafe {
                rule_slots(table)
                    .add(present.len())
                    .copy_from_nonoverlapping(rules.as_ptr(), rules.len());
                table.as_ref().len().store(count, Ordering::Release);
            }
            return;
        }

        let size = impl_rule_table_alloc_size(len.next_power_of_two());
        let layout = rule_table_layout(size);
        // SAFETY: the layout has a non-zero size.
        let raw = NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })
            .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
        // SAFETY: the allocation has room for `len` rules, and a zeroed length.
        let table = unsafe {
            write_header(raw.as_ptr(), ObjectLayout::ImplRuleTable);
            let table = ThinPtr::<ImplRuleTableObject>::from_addr(raw.cast());
            let slots = rule_slots(table);
            slots.copy_from_nonoverlapping(present.as_ptr(), present.len());
            slots
                .add(present.len())
                .copy_from_nonoverlapping(rules.as_ptr(), rules.len());
            table.as_ref().len().store(count, Ordering::Release);
            table
        };
        slot.replace(old, table)
            .expect("the registry lock admits one writer");
        self.rule_tables.insert(raw, size);
    }
}

fn rule_table_layout(size: usize) -> std::alloc::Layout {
    std::alloc::Layout::from_size_align(size, 16).expect("rule table layout")
}

#[derive(Default)]
pub struct Registry {
    /// The first type tag of a dynamic declaration, set by the first graft.
    /// Programs that load no package never take the lock.
    first_tag: OnceLock<u64>,
    inner: RwLock<Inner>,
    /// Counts the times impl rules were added, so that each worker clears its
    /// cache of resolved virtual calls.
    virtual_cache_epoch: AtomicU64,
}

// SAFETY: the pointers refer to arena objects that live as long as the
// registry; access goes through the lock.
unsafe impl Send for Registry {}
unsafe impl Sync for Registry {}

impl Registry {
    /// `None` if no package was ever loaded.
    fn read(&self) -> Option<std::sync::RwLockReadGuard<'_, Inner>> {
        self.first_tag.get()?;
        Some(self.inner.read().unwrap_or_else(PoisonError::into_inner))
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn virtual_cache_epoch(&self) -> u64 {
        self.virtual_cache_epoch.load(Ordering::Acquire)
    }

    pub(crate) fn class_hooks(&self, tag: TypeTag) -> Option<ClassHooks> {
        if tag.raw() < *self.first_tag.get()? {
            return None;
        }
        self.read()?.class_hooks.get(&tag.raw()).copied()
    }

    pub(crate) fn type_template(&self, ty_idx: usize) -> Option<&TyTemplate<TypeHead>> {
        let inner = self.read()?;
        let idx = u32::try_from(ty_idx).ok()?;
        let at = inner.scions.partition_point(|s| s.type_end <= idx);
        let entry = inner.scions.get(at)?;
        let local = idx.checked_sub(entry.type_base)? as usize;
        // SAFETY: the box is neither changed nor dropped before `release`.
        unsafe { boxed(&entry.type_templates) }.get(local)?.as_ref()
    }

    pub(crate) fn interface_assoc_names(&self, iface: ThinPtr<InterfaceObject>) -> Option<&[Name]> {
        let inner = self.read()?;
        let names = inner.interface_assoc_names.get(&address(iface))?;
        // SAFETY: the box is neither changed nor dropped before `release`.
        Some(unsafe { boxed(names) })
    }

    pub(crate) fn interface_requires(
        &self,
        iface: ThinPtr<InterfaceObject>,
    ) -> Option<&[TyTemplateInterface<TypeHead>]> {
        let inner = self.read()?;
        let requires = inner.interface_requires.get(&address(iface))?;
        // SAFETY: the box is neither changed nor dropped before `release`.
        Some(unsafe { boxed(requires) })
    }

    /// Publishes a registered package into `loaded_packages()`, once its
    /// `$init` has succeeded, so that compilations can depend on it. A package
    /// whose `$init` fails is just never published.
    pub fn publish_package(&self, package_id: u32, pkg: ThinPtr<PackageObject>) {
        self.write().loaded.push((package_id, pkg));
    }

    /// Allocates the ids of a scion being grafted into `host`, or `None` if
    /// there are not enough left.
    pub(crate) fn alloc_scion_ids(
        &self,
        host: &MaterializedProgram,
        own_tags: u32,
        type_count: u32,
        globals_len: u32,
        own_globals: u32,
    ) -> Option<ScionIds> {
        let mut inner = self.write();
        let mut ids = match inner.next {
            Some(next) => next,
            None => ScionIds {
                package_id: u32::try_from(host.packages().len()).ok()?,
                tag_base: host.max_type_tag().checked_add(1)?,
                type_base: u32::try_from(host.types().len()).ok()?,
                global_base: 0,
            },
        };
        ids.global_base = ids.global_base.max(globals_len);
        inner.next = Some(ScionIds {
            package_id: ids.package_id.checked_add(1)?,
            tag_base: ids.tag_base.checked_add(u64::from(own_tags))?,
            type_base: ids.type_base.checked_add(type_count)?,
            global_base: ids.global_base.checked_add(own_globals)?,
        });
        self.first_tag.get_or_init(|| ids.tag_base);
        Some(ids)
    }

    /// Registers a grafted scion's arena, package, class hooks, type templates,
    /// and foreign-interface `impl_rules` (appended onto `dynamic_rules`).
    ///
    /// Such a rule names a class or enum of the new package in its target or
    /// interface arguments (the orphan rule, E0139), and follows the older
    /// rules. So it only applies to types that did not exist before, and a
    /// package whose `$init` fails can leave its rules behind.
    ///
    /// # Panics
    /// If the compiler let a rule through that breaks the orphan rule.
    pub(crate) fn register_scion(
        &self,
        entry: ScionEntry,
        assoc_names: HashMap<usize, Box<[Name]>>,
        requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>>,
    ) {
        let data = unsafe { entry.arena.as_ref() }
            .sections()
            .data
            .range_in(entry.arena);
        let pkg = unsafe { entry.package.as_ref() };
        let impl_rules = unsafe { pkg.impl_rules.as_slice_unchecked() };
        for MapEntry { key, value } in impl_rules {
            // The scion's own interfaces list their rules themselves.
            if !data.contains(&address(*key)) {
                for rule in unsafe { value.as_slice_unchecked() } {
                    assert_names_own_type(rule, &data);
                }
            }
        }
        let mut inner = self.write();
        for MapEntry { value: cls, .. } in unsafe { pkg.classes.as_slice_unchecked() } {
            let cls = unsafe { cls.as_ref() };
            let hooks = ClassHooks::from_class(cls);
            if !hooks.is_empty() {
                inner.class_hooks.insert(cls.type_tag().raw(), hooks);
            }
        }
        for MapEntry {
            key: iface,
            value: rules,
        } in impl_rules
        {
            let rules = unsafe { rules.as_slice_unchecked() };
            if rules.is_empty() || data.contains(&address(*iface)) {
                continue;
            }
            let rules: Vec<_> = rules
                .iter()
                .map(|rule| unsafe { ThinPtr::from_addr(NonNull::from(rule).cast()) })
                .collect();
            inner.append_rules(*iface, &rules);
            self.virtual_cache_epoch.fetch_add(1, Ordering::Release);
        }
        inner.interface_assoc_names.extend(assoc_names);
        inner.interface_requires.extend(requires);
        let at = inner
            .scions
            .partition_point(|s| s.package_id < entry.package_id);
        inner.scions.insert(at, entry);
    }

    /// A registered package by runtime id, published or not: code of a package
    /// runs during its `$init`, and can still run after that fails.
    pub(crate) fn package_by_runtime_id(&self, id: u32) -> Option<ThinPtr<PackageObject>> {
        let inner = self.read()?;
        let at = inner
            .scions
            .binary_search_by_key(&id, |s| s.package_id)
            .ok()?;
        Some(inner.scions[at].package)
    }

    /// Inverse of [`Self::package_by_runtime_id`].
    pub(crate) fn runtime_id_of_package(&self, pkg: ThinPtr<PackageObject>) -> Option<u32> {
        let inner = self.read()?;
        let entry = inner.scions.iter().find(|s| s.package == pkg)?;
        Some(entry.package_id)
    }

    /// The published packages, in load order, with their runtime ids.
    pub fn loaded_packages(&self) -> Vec<(u32, ThinPtr<PackageObject>)> {
        self.read().map_or_else(Vec::new, |i| i.loaded.clone())
    }

    pub(crate) fn package_diagnostics(
        &self,
        pkg: ThinPtr<PackageObject>,
    ) -> Vec<crate::runtime_compile::CompileDiagnostic> {
        self.read()
            .and_then(|inner| {
                let entry = inner.scions.iter().find(|s| s.package == pkg)?;
                Some(entry.diagnostics.to_vec())
            })
            .unwrap_or_default()
    }

    pub(crate) unsafe fn release(&self) {
        let mut inner = self.write();
        for entry in inner.scions.drain(..) {
            unsafe { PackageArena::release(entry.arena) };
            drop(entry.resources);
        }
        for (table, size) in inner.rule_tables.drain() {
            unsafe { std::alloc::dealloc(table.as_ptr(), rule_table_layout(size)) };
        }
    }
}

/// Checks the orphan rule (E0139) on `rule`, which implements another package's
/// interface: its target or one of its interface arguments is a class or enum
/// in `own`, the data of the package it comes from.
fn assert_names_own_type(rule: &ImplRuleObject, own: &std::ops::Range<usize>) {
    let args = unsafe { rule.interface_args.as_slice_unchecked() };
    let is_own = |ty: &TyTemplate<TypeHead>| {
        matches!(ty, TyTemplate::Class(head, _) | TyTemplate::Enum(head)
            if own.contains(&head.declaration().addr().as_ptr().addr()))
    };
    assert!(
        is_own(&rule.for_ty_pattern) || args.iter().any(is_own),
        "a package loaded at run time implements a foreign interface for foreign types (E0139)"
    );
}

fn address(iface: ThinPtr<InterfaceObject>) -> usize {
    iface.addr().as_ptr().addr()
}

/// The contents of `slice`, borrowed for longer than the box itself, which may
/// move.
///
/// # Safety
/// The contents must stay unchanged and allocated for `'a`.
const unsafe fn boxed<'a, T>(slice: &[T]) -> &'a [T] {
    unsafe { std::slice::from_raw_parts(slice.as_ptr(), slice.len()) }
}

/// The slots after the header of `table`.
fn rule_slots(table: ThinPtr<ImplRuleTableObject>) -> *mut ThinPtr<ImplRuleObject> {
    // SAFETY: the slots are in the table's allocation.
    unsafe {
        table
            .addr()
            .as_ptr()
            .cast::<u8>()
            .add(IMPL_RULE_TABLE_RULES_OFFSET)
            .cast()
    }
}

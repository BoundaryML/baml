use std::{ffi::c_void, sync::RwLock};

use bex2_heap_types::Value;
pub use bex2_heap_types::site_table::{
    FRAME_ALIGN, FRAME_SITE_OFFSET, FrameSlot, INVALID_SITE_ID, MAX_FRAME_SIZE, SITE_ENTRY_WORDS,
    SITE_TABLE_HEADER_WORDS, SITE_TABLE_VERSION, SLOT_VALUE_BIT, SiteDesc, SiteInfo, SiteTable,
    SiteTableError, SlotKind, encode_site_table,
};

use crate::{collector::RootVisitor, stack_maps::STACK_MAP_VALUE};

const _: () = assert!(SLOT_VALUE_BIT as usize == STACK_MAP_VALUE);

#[derive(Clone, Copy)]
struct SiteRef {
    table: SiteTable<'static>,
    index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiteHeader {
    pub frame_size: u32,
    pub resume_thunk: u32,
}

pub struct SiteRegistry {
    sites: RwLock<Vec<Option<SiteRef>>>,
}

impl Default for SiteRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SiteRegistry {
    pub const fn new() -> Self {
        Self {
            sites: RwLock::new(Vec::new()),
        }
    }

    pub fn register_counted(
        &self,
        site_base: u32,
        words: &'static [u32],
    ) -> Result<u32, SiteTableError> {
        let table = SiteTable::parse(words)?;
        if site_base == INVALID_SITE_ID {
            return Err(SiteTableError::ZeroSiteBase);
        }
        let count = table.site_count();
        let end = site_base
            .checked_add(count)
            .ok_or(SiteTableError::SiteIdOverflow)?;
        if count == 0 {
            return Ok(0);
        }
        let mut sites = self
            .sites
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (start, end) = (site_base as usize, end as usize);
        if sites
            .get(start..end.min(sites.len()))
            .is_some_and(|range| range.iter().any(Option::is_some))
        {
            return Err(SiteTableError::Overlap {
                site_base,
                sites: count,
            });
        }
        if sites.len() < end {
            sites.resize(end, None);
        }
        for index in 0..count {
            sites[start + index as usize] = Some(SiteRef { table, index });
        }
        Ok(count)
    }

    pub fn register(&self, site_base: u32, words: &'static [u32]) -> Result<(), SiteTableError> {
        self.register_counted(site_base, words).map(|_| ())
    }

    pub unsafe fn register_raw_counted(
        &self,
        site_base: u32,
        table: *const u32,
    ) -> Result<u32, SiteTableError> {
        let declared = unsafe { u32::from_le(table.add(1).read()) } as usize;
        let len = declared.max(SITE_TABLE_HEADER_WORDS);
        let words = unsafe { std::slice::from_raw_parts(table, len) };
        self.register_counted(site_base, words)
    }

    pub unsafe fn register_raw(
        &self,
        site_base: u32,
        table: *const u32,
    ) -> Result<(), SiteTableError> {
        unsafe { self.register_raw_counted(site_base, table) }.map(|_| ())
    }

    pub fn unregister(&self, site_base: u32, site_count: u32) {
        if site_base == INVALID_SITE_ID || site_count == 0 {
            return;
        }
        let mut sites = self
            .sites
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let start = site_base as usize;
        let end = start.saturating_add(site_count as usize).min(sites.len());
        if start < end {
            sites[start..end].fill(None);
        }
    }

    pub fn lookup(&self, site: u32) -> Option<SiteHeader> {
        let sites = self
            .sites
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let info = Self::lookup_in(&sites, site)?;
        Some(SiteHeader {
            frame_size: info.frame_size,
            resume_thunk: info.resume_thunk,
        })
    }

    fn lookup_in(sites: &[Option<SiteRef>], site: u32) -> Option<SiteInfo<'static>> {
        let r = (*sites.get(site as usize)?)?;
        Some(r.table.site_unchecked(r.index))
    }

    pub unsafe fn walk_frames(
        &self,
        top_fp: usize,
        stack_base: usize,
        mut visit: impl FnMut(usize, SlotKind),
    ) {
        if top_fp == 0 || top_fp == stack_base {
            return;
        }
        debug_assert_eq!(
            top_fp % FRAME_ALIGN,
            0,
            "misaligned frame pointer {top_fp:#x}"
        );
        debug_assert!(
            top_fp < stack_base,
            "top_fp {top_fp:#x} above stack base {stack_base:#x}"
        );
        let sites = self
            .sites
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut fp = top_fp;
        while fp < stack_base {
            let site = unsafe { ((fp + FRAME_SITE_OFFSET) as *const u32).read() };
            debug_assert_ne!(site, INVALID_SITE_ID, "frame at {fp:#x} has site id 0");
            let Some(info) = Self::lookup_in(&sites, site) else {
                debug_assert!(false, "frame at {fp:#x} has unregistered site id {site}");
                return;
            };
            let next = fp
                .checked_add(info.frame_size as usize)
                .filter(|&next| next <= stack_base);
            let Some(next) = next else {
                debug_assert!(
                    false,
                    "frame at {fp:#x} of {} bytes ends past the stack base {stack_base:#x}",
                    info.frame_size
                );
                return;
            };
            for slot in info.slots() {
                visit(fp + slot.offset as usize, slot.kind);
            }
            fp = next;
        }
        debug_assert_eq!(fp, stack_base, "frame walk overshot the stack base");
    }
}

static SITES: SiteRegistry = SiteRegistry::new();

pub fn site_registry() -> &'static SiteRegistry {
    &SITES
}

pub fn register_module_sites(site_base: u32, words: &'static [u32]) -> Result<(), SiteTableError> {
    SITES.register(site_base, words)
}

pub unsafe fn register_module_sites_raw_counted(
    site_base: u32,
    table: *const u32,
) -> Result<u32, SiteTableError> {
    unsafe { SITES.register_raw_counted(site_base, table) }
}

pub unsafe fn register_module_sites_raw(
    site_base: u32,
    table: *const u32,
) -> Result<(), SiteTableError> {
    unsafe { SITES.register_raw(site_base, table) }
}

pub fn unregister_module_sites(site_base: u32, site_count: u32) {
    SITES.unregister(site_base, site_count);
}

pub fn lookup_site(site: u32) -> Option<SiteHeader> {
    SITES.lookup(site)
}

pub unsafe fn walk_frame_stack(top_fp: usize, stack_base: usize, visitor: &mut dyn RootVisitor) {
    unsafe { walk_frame_stack_in(&SITES, top_fp, stack_base, visitor) }
}

pub unsafe fn walk_frame_stack_in(
    registry: &SiteRegistry,
    top_fp: usize,
    stack_base: usize,
    visitor: &mut dyn RootVisitor,
) {
    unsafe {
        registry.walk_frames(top_fp, stack_base, |addr, kind| match kind {
            SlotKind::Value => visitor.visit_value(addr as *mut Value, true),
            SlotKind::RawPointer => visitor.visit_word(addr as *mut usize),
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunningStack {
    pub top_fp: usize,
    pub stack_base: usize,
}

pub type RunningStackFn = unsafe fn(ext_ptr: *mut c_void) -> RunningStack;

static RUNNING_STACK_FN: RwLock<Option<RunningStackFn>> = RwLock::new(None);

pub fn set_running_stack_fn(f: RunningStackFn) {
    *RUNNING_STACK_FN
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f);
}

pub fn running_stack_fn() -> Option<RunningStackFn> {
    *RUNNING_STACK_FN
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(offset: u32) -> FrameSlot {
        FrameSlot {
            offset,
            kind: SlotKind::Value,
        }
    }

    fn raw(offset: u32) -> FrameSlot {
        FrameSlot {
            offset,
            kind: SlotKind::RawPointer,
        }
    }

    fn leak(words: Vec<u32>) -> &'static [u32] {
        Box::leak(words.into_boxed_slice())
    }

    struct Recorder {
        base: usize,
        seen: Vec<(usize, &'static str)>,
    }

    impl RootVisitor for Recorder {
        unsafe fn visit_word(&mut self, slot: *mut usize) {
            self.seen.push((slot as usize - self.base, "word"));
        }
        unsafe fn visit_value(&mut self, slot: *mut Value, in_frame: bool) {
            assert!(in_frame);
            self.seen.push((slot as usize - self.base, "value"));
        }
    }

    #[repr(C, align(16))]
    struct Stack([u8; 512]);

    impl Stack {
        fn new() -> Box<Self> {
            Box::new(Self([0; 512]))
        }
        fn base(&self) -> usize {
            self.0.as_ptr() as usize
        }
        fn set_site(&mut self, offset: usize, site: u32) {
            self.0[offset..offset + 4].copy_from_slice(&site.to_le_bytes());
        }
    }

    #[test]
    fn registry_assigns_global_ids_and_rejects_overlap() {
        let registry = SiteRegistry::new();
        let a = leak(encode_site_table(&[
            SiteDesc {
                frame_size: 16,
                ..SiteDesc::default()
            },
            SiteDesc {
                frame_size: 32,
                ..SiteDesc::default()
            },
        ]));
        let b = leak(encode_site_table(&[SiteDesc {
            frame_size: 48,
            ..SiteDesc::default()
        }]));
        assert_eq!(
            registry.register(0, a).unwrap_err(),
            SiteTableError::ZeroSiteBase
        );
        registry.register(1, a).unwrap();
        assert!(matches!(
            registry.register(2, b),
            Err(SiteTableError::Overlap { .. })
        ));
        registry.register(10, b).unwrap();
        assert!(registry.lookup(0).is_none());
        assert_eq!(registry.lookup(1).unwrap().frame_size, 16);
        assert_eq!(registry.lookup(2).unwrap().frame_size, 32);
        assert!(registry.lookup(3).is_none());
        assert_eq!(registry.lookup(10).unwrap().frame_size, 48);
        assert!(registry.lookup(11).is_none());
        assert_eq!(
            registry.register(u32::MAX, a).unwrap_err(),
            SiteTableError::SiteIdOverflow
        );

        let c = leak(encode_site_table(&[SiteDesc {
            frame_size: 64,
            ..SiteDesc::default()
        }]));
        unsafe { registry.register_raw(20, c.as_ptr()) }.unwrap();
        assert_eq!(registry.lookup(20).unwrap().frame_size, 64);
    }

    #[test]
    fn walks_multi_frame_stack_with_both_slot_kinds() {
        let registry = SiteRegistry::new();
        let table = leak(encode_site_table(&[
            SiteDesc {
                frame_size: 48,
                resume_thunk: 3,
                slots: vec![raw(8), value(16), value(32)],
            },
            SiteDesc {
                frame_size: 32,
                resume_thunk: 0,
                slots: vec![],
            },
            SiteDesc {
                frame_size: 64,
                resume_thunk: 0,
                slots: vec![value(48), raw(24)],
            },
        ]));
        registry.register(100, table).unwrap();

        let mut stack = Stack::new();
        stack.set_site(256, 100);
        stack.set_site(304, 101);
        stack.set_site(336, 102);
        let base = stack.base();

        let mut rec = Recorder {
            base,
            seen: Vec::new(),
        };
        unsafe { walk_frame_stack_in(&registry, base + 256, base + 400, &mut rec) };
        assert_eq!(
            rec.seen,
            vec![
                (256 + 8, "word"),
                (256 + 16, "value"),
                (256 + 32, "value"),
                (336 + 48, "value"),
                (336 + 24, "word"),
            ]
        );

        rec.seen.clear();
        unsafe { walk_frame_stack_in(&registry, base + 336, base + 400, &mut rec) };
        assert_eq!(rec.seen, vec![(336 + 48, "value"), (336 + 24, "word")]);

        rec.seen.clear();
        unsafe { walk_frame_stack_in(&registry, base + 400, base + 400, &mut rec) };
        unsafe { walk_frame_stack_in(&registry, 0, base + 400, &mut rec) };
        assert!(rec.seen.is_empty());
    }

    #[test]
    fn walks_frames_without_reference_slots() {
        let registry = SiteRegistry::new();
        let table = leak(encode_site_table(&[SiteDesc {
            frame_size: 16,
            resume_thunk: 0,
            slots: vec![],
        }]));
        registry.register(1, table).unwrap();
        let mut stack = Stack::new();
        for fp in [0, 16, 32, 48] {
            stack.set_site(fp, 1);
        }
        let mut count = 0;
        unsafe {
            registry.walk_frames(stack.base(), stack.base() + 64, |_, _| count += 1);
        }
        assert_eq!(count, 0);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "site id 0")]
    fn zero_site_id_asserts() {
        let registry = SiteRegistry::new();
        let stack = Stack::new();
        unsafe { registry.walk_frames(stack.base(), stack.base() + 32, |_, _| {}) };
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "unregistered site id 7")]
    fn unknown_site_id_asserts() {
        let registry = SiteRegistry::new();
        let mut stack = Stack::new();
        stack.set_site(0, 7);
        unsafe { registry.walk_frames(stack.base(), stack.base() + 32, |_, _| {}) };
    }

    #[test]
    fn frame_ending_past_the_stack_base_is_not_scanned() {
        let registry = SiteRegistry::new();
        let table = leak(encode_site_table(&[
            SiteDesc {
                frame_size: 16,
                resume_thunk: 0,
                slots: vec![raw(8)],
            },
            SiteDesc {
                frame_size: 64,
                resume_thunk: 0,
                slots: vec![value(16)],
            },
        ]));
        registry.register(1, table).unwrap();
        let mut stack = Stack::new();
        stack.set_site(0, 1);
        stack.set_site(16, 2);
        let mut seen = Vec::new();
        let walk = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            registry.walk_frames(stack.base(), stack.base() + 48, |addr, _| {
                seen.push(addr - stack.base());
            });
        }));
        assert_eq!(walk.is_err(), cfg!(debug_assertions));
        assert_eq!(seen, vec![8]);
    }
}

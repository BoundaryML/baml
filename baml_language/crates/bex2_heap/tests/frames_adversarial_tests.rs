#![allow(unsafe_code, clippy::cast_possible_truncation)]

use bex2_heap::{
    FrameSlot, GrowOnlyRegions, MIN_MAX_HEAP_BYTES, REGION_ALIGN, RootVisitor, SiteDesc,
    SiteRegistry, SiteTable, SiteTableError, SlotKind, WASM_PAGE_SIZE, encode_site_table,
    split_heap_budget, walk_frame_stack_in,
};
use bex2_heap_types::Value;

fn leak(words: Vec<u32>) -> &'static [u32] {
    Box::leak(words.into_boxed_slice())
}

fn one_site(frame_size: u32, slots: Vec<FrameSlot>) -> &'static [u32] {
    leak(encode_site_table(&[SiteDesc {
        frame_size,
        resume_thunk: 0,
        slots,
    }]))
}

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

#[test]
fn adjacent_ranges_register_and_lookups_just_outside_fail() {
    let reg = SiteRegistry::new();
    let three = leak(encode_site_table(&[
        SiteDesc {
            frame_size: 16,
            ..SiteDesc::default()
        },
        SiteDesc {
            frame_size: 32,
            ..SiteDesc::default()
        },
        SiteDesc {
            frame_size: 48,
            ..SiteDesc::default()
        },
    ]));
    reg.register(10, three).unwrap();
    reg.register(13, one_site(64, vec![])).unwrap();
    reg.register(9, one_site(80, vec![])).unwrap();
    assert!(matches!(
        reg.register(12, one_site(16, vec![])),
        Err(SiteTableError::Overlap { .. })
    ));
    assert!(matches!(
        reg.register(
            8,
            leak(encode_site_table(&vec![
                SiteDesc {
                    frame_size: 16,
                    ..SiteDesc::default()
                };
                2
            ]))
        ),
        Err(SiteTableError::Overlap { .. })
    ));
    assert!(reg.lookup(8).is_none());
    assert_eq!(reg.lookup(9).unwrap().frame_size, 80);
    assert_eq!(reg.lookup(10).unwrap().frame_size, 16);
    assert_eq!(reg.lookup(12).unwrap().frame_size, 48);
    assert_eq!(reg.lookup(13).unwrap().frame_size, 64);
    assert!(reg.lookup(14).is_none());
    assert!(reg.lookup(u32::MAX).is_none());
    assert!(reg.lookup(0).is_none());
}

#[test]
fn a_failed_registration_registers_nothing() {
    let reg = SiteRegistry::new();
    let mut words = encode_site_table(&[
        SiteDesc {
            frame_size: 16,
            ..SiteDesc::default()
        },
        SiteDesc {
            frame_size: 32,
            slots: vec![value(16)],
            ..SiteDesc::default()
        },
    ]);
    let last = words.len() - 1;
    words[last] = value(32).encode();
    assert!(matches!(
        reg.register(1, leak(words)),
        Err(SiteTableError::BadSlot { .. })
    ));
    assert!(reg.lookup(1).is_none());
    assert!(reg.lookup(2).is_none());
    reg.register(1, one_site(16, vec![])).unwrap();
}

#[test]
fn malformed_tables_are_rejected() {
    assert!(SiteTable::parse(&[1, 2, 0]).is_err());
    assert!(SiteTable::parse(&[1, 4, 0]).is_err());
    assert!(SiteTable::parse(&[1, 3, u32::MAX]).is_err());
    assert!(SiteTable::parse(&[1, 7, 1, 16, 0, 6, u32::MAX]).is_err());
    assert!(SiteTable::parse(&[1, 7, 1, 16, 0, 2, 0]).is_err());
    assert!(SiteTable::parse(&[1, 7, 1, 16, 0, 5, 0]).is_err());
    assert!(SiteTable::parse(&[1, 7, 1, 8, 0, 6, 0]).is_err());
    assert!(SiteTable::parse(&[1, 8, 1, 32, 0, 6, 1, 12]).is_err());
    assert!(SiteTable::parse(&[1, 8, 1, 32, 0, 6, 1, 8 | 1]).is_err());
    assert!(SiteTable::parse(&[1, 8, 1, 32, 0, 6, 1, 32]).is_err());
    assert!(SiteTable::parse(&[1, 8, 1, 32, 0, 6, 1, 0xFFFF_FFF8]).is_err());
    assert!(SiteTable::parse(&[1, 3, 0]).is_ok());
}

#[test]
fn empty_table_at_the_top_of_the_id_space_needs_no_storage() {
    let reg = SiteRegistry::new();
    reg.register(u32::MAX, leak(vec![1, 3, 0])).unwrap();
    reg.register(1, one_site(16, vec![])).unwrap();
}

struct Count(usize);

impl RootVisitor for Count {
    unsafe fn visit_word(&mut self, _slot: *mut usize) {
        self.0 += 1;
    }
    unsafe fn visit_value(&mut self, _slot: *mut Value, _in_frame: bool) {
        self.0 += 1;
    }
}

#[repr(C, align(16))]
struct Stack([u8; 4096]);

#[test]
fn walk_of_a_full_stack_visits_every_frame() {
    let reg = SiteRegistry::new();
    reg.register(1, one_site(16, vec![raw(8)])).unwrap();
    let mut stack = Box::new(Stack([0; 4096]));
    for fp in (0..4096).step_by(16) {
        stack.0[fp..fp + 4].copy_from_slice(&1u32.to_le_bytes());
    }
    let base = stack.0.as_ptr() as usize;
    let mut c = Count(0);
    unsafe { walk_frame_stack_in(&reg, base, base + 4096, &mut c) };
    assert_eq!(c.0, 256);
}

#[test]
fn budget_split_at_the_edges() {
    const MIB: usize = 1024 * 1024;
    for max in [
        MIN_MAX_HEAP_BYTES - 1,
        MIN_MAX_HEAP_BYTES,
        MIN_MAX_HEAP_BYTES + 1,
        MIN_MAX_HEAP_BYTES + REGION_ALIGN - 1,
        (u32::MAX as usize) & !(REGION_ALIGN - 1),
        u32::MAX as usize,
        usize::MAX,
    ] {
        let (n, o, l) = split_heap_budget(max);
        assert!((2 * REGION_ALIGN..=64 * MIB).contains(&n), "{max}");
        assert!(o >= REGION_ALIGN && l >= REGION_ALIGN, "{max}");
        assert_eq!((n + o + l) % REGION_ALIGN, 0);
        assert!(n + o + l <= max.max(MIN_MAX_HEAP_BYTES));
    }
}

#[test]
fn reused_region_is_reported_for_zero_fill_and_best_fit_is_not_required() {
    let mut regions = GrowOnlyRegions::new();
    let mut next = 0usize;
    let mut grow = |pages: usize| {
        let start = next;
        next += pages * WASM_PAGE_SIZE;
        Some(start)
    };
    let (s, l, b, reused) = regions.take(10, 16, &mut grow).unwrap();
    assert!(!reused && b == s && l == 10);
    regions.give_back(s, l);
    let (_, _, _, reused) = regions.take(WASM_PAGE_SIZE + 1, 16, &mut grow).unwrap();
    assert!(!reused);
    let (s2, l2, _, reused) = regions.take(WASM_PAGE_SIZE, 16, &mut grow).unwrap();
    assert!(reused && s2 == s && l2 == WASM_PAGE_SIZE);
    assert!(regions.take(usize::MAX - 10, 16, &mut grow).is_none());
}

#[test]
fn region_ending_at_the_top_of_the_address_space_is_refused() {
    let mut regions = GrowOnlyRegions::new();
    let pages = 4;
    let start = 0usize.wrapping_sub(pages * WASM_PAGE_SIZE);
    let got = regions.take(pages * WASM_PAGE_SIZE, 16, |n| {
        assert_eq!(n, pages);
        Some(start)
    });
    if let Some((s, l, b, _)) = got {
        assert!(
            s.checked_add(l).is_some() && b.checked_add(pages * WASM_PAGE_SIZE).is_some(),
            "region [{s:#x}, +{l:#x}) wraps around the address space"
        );
    }
}

//! The site table binary format shared by the wasm emitter and the runtime.
//!
//! Compiled wasm code keeps every value that is live across a safepoint in a
//! frame on a task stack in linear memory (see `WASM_BACKEND.md`,
//! "Linear-memory frames"). Each compiled module carries one site table that
//! describes, for every call site, the size of the enclosing frame, the resume
//! thunk, and the frame slots that hold heap references. This module defines
//! that format: [`encode_site_table`] produces it and [`SiteTable::parse`]
//! validates it. It has no dependencies on the runtime, so the emitter (through
//! the `bex2_abi::site_table` re-export) and the collector (`bex2_heap::frames`)
//! use the same code.
//!
//! A frame starts at its frame pointer `fp`, which is 16-byte aligned:
//!
//! | Offset | Contents |
//! |---|---|
//! | 0 | `site: u32`, global id of the call site executing in this frame |
//! | 4 | reserved, zero |
//! | 8.. | spill slots |
//!
//! Frames are contiguous and carry no link: the caller's frame begins at
//! `fp + frame_size`, where `frame_size` comes from the site entry.
//!
//! # Encoding
//!
//! The table is a sequence of little-endian `u32` words, read in place:
//!
//! ```text
//! word 0               SITE_TABLE_VERSION (1)
//! word 1               L, total length of the table in words, header included
//! word 2               N, number of sites in the module
//! words 3 .. 3+3N      N site entries of 3 words; entry i is the site with
//!                      module-local index i:
//!                        +0  frame size in bytes: a multiple of 16, at least
//!                            16 and at most MAX_FRAME_SIZE (1 MiB)
//!                        +1  resume thunk table index, 0 if the site cannot suspend
//!                        +2  word index, from the start of the table, of the
//!                            site's slot list
//! words 3+3N .. L      slot lists. A slot list is a count C followed by C slot
//!                      words. Sites with the same slots may share one list.
//! ```
//!
//! A slot word is the byte offset of a reference slot from the frame pointer,
//! with bit 0 set ([`SLOT_VALUE_BIT`]) when the slot holds a 16-byte `Value`
//! and clear when it holds an 8-byte raw heap pointer:
//!
//! - a `Value` slot has an offset that is a multiple of 16 and at least 16, and
//!   ends within the frame;
//! - a raw-pointer slot has an offset that is a multiple of 8 and at least 8, and
//!   ends within the frame. On wasm32 the pointer is in the low 4 bytes and the
//!   high 4 bytes are zero, as for every pointer slot (see [`crate::AbiSlot`]);
//! - no two slots of one list overlap. Slots may appear in any order.
//!
//! [`SiteTable::parse`] checks all of this once, when a module registers its
//! table, so lookups and the frame walker do no bounds or format checks of
//! their own and never allocate.
//!
//! # Site ids
//!
//! A module registers its table with a `site_base`; the site with local index
//! `i` has global id `site_base + i`. Global id 0 ([`INVALID_SITE_ID`]) is
//! reserved to mean "no frame / invalid", so `site_base` is at least 1.

use std::fmt;

/// Bit 0 of a slot word: set for a 16-byte `Value` slot, clear for an 8-byte
/// raw-pointer slot. Equal to the collector's `STACK_MAP_VALUE`.
pub const SLOT_VALUE_BIT: u32 = 1;

/// Version number in word 0 of every site table.
pub const SITE_TABLE_VERSION: u32 = 1;
/// Number of header words before the site entries.
pub const SITE_TABLE_HEADER_WORDS: usize = 3;
/// Number of words in one site entry.
pub const SITE_ENTRY_WORDS: usize = 3;
/// Byte offset of the `u32` site id within a frame.
pub const FRAME_SITE_OFFSET: usize = 0;
/// Required alignment of frame pointers and frame sizes.
pub const FRAME_ALIGN: usize = 16;
/// The reserved global site id meaning "no frame / invalid".
pub const INVALID_SITE_ID: u32 = 0;
/// Largest frame size a site entry may declare, in bytes. A compiled
/// function's frame is at most a few hundred kilobytes, and a frame larger
/// than the task stack (256 KiB by default) overflows it on entry anyway. The
/// bound keeps `fp + frame_size` far from the top of a 32-bit address space
/// for any frame pointer inside a task stack.
pub const MAX_FRAME_SIZE: u32 = 1 << 20;

/// Why a site table was rejected by [`SiteTable::parse`] or by the runtime's
/// site registry (`bex2_heap::SiteRegistry::register`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteTableError {
    /// The table is shorter than its header or than the length it declares.
    Truncated {
        declared_words: usize,
        actual_words: usize,
    },
    /// Word 0 is not [`SITE_TABLE_VERSION`].
    UnsupportedVersion(u32),
    /// The site entries do not fit in the declared length.
    EntriesOutOfBounds { sites: usize },
    /// A frame size is zero, not a multiple of [`FRAME_ALIGN`], or larger
    /// than [`MAX_FRAME_SIZE`].
    BadFrameSize { site: usize, frame_size: u32 },
    /// A slot list starts inside the header or entries, or runs past the table.
    SlotListOutOfBounds { site: usize },
    /// A slot offset is misaligned, overlaps the frame header, or ends past the frame.
    BadSlot { site: usize, slot: u32 },
    /// Two slots of one slot list overlap. `first` and `second` are their slot
    /// words.
    OverlappingSlots {
        site: usize,
        first: u32,
        second: u32,
    },
    /// `site_base` is 0, which would give a site the reserved id.
    ZeroSiteBase,
    /// `site_base + site count` does not fit in a `u32`.
    SiteIdOverflow,
    /// The id range overlaps a range that is already registered.
    Overlap { site_base: u32, sites: u32 },
}

impl fmt::Display for SiteTableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated {
                declared_words,
                actual_words,
            } => write!(
                f,
                "site table truncated: declares {declared_words} words, has {actual_words}"
            ),
            Self::UnsupportedVersion(v) => write!(f, "unsupported site table version {v}"),
            Self::EntriesOutOfBounds { sites } => {
                write!(f, "{sites} site entries do not fit in the site table")
            }
            Self::BadFrameSize { site, frame_size } => {
                write!(
                    f,
                    "site {site}: frame size {frame_size} is not a positive multiple of 16 \
                     of at most {MAX_FRAME_SIZE} bytes"
                )
            }
            Self::SlotListOutOfBounds { site } => {
                write!(f, "site {site}: slot list lies outside the slot-list area")
            }
            Self::BadSlot { site, slot } => write!(f, "site {site}: invalid slot word {slot:#x}"),
            Self::OverlappingSlots {
                site,
                first,
                second,
            } => write!(
                f,
                "site {site}: slot words {first:#x} and {second:#x} overlap"
            ),
            Self::ZeroSiteBase => write!(f, "site_base 0 would assign the reserved site id 0"),
            Self::SiteIdOverflow => write!(f, "site ids overflow u32"),
            Self::Overlap { site_base, sites } => write!(
                f,
                "site ids {site_base}..{} overlap a registered module",
                u64::from(*site_base) + u64::from(*sites)
            ),
        }
    }
}

impl std::error::Error for SiteTableError {}

/// Kind of a reference slot in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    /// A 16-byte `Value`.
    Value,
    /// An 8-byte slot holding a raw heap pointer (or 0) in its low bytes.
    RawPointer,
}

/// One reference slot of a site: its byte offset from the frame pointer and kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSlot {
    pub offset: u32,
    pub kind: SlotKind,
}

impl FrameSlot {
    /// Decodes a slot word (offset with [`SLOT_VALUE_BIT`] in bit 0).
    #[inline]
    pub const fn decode(word: u32) -> Self {
        if word & SLOT_VALUE_BIT != 0 {
            Self {
                offset: word & !(SLOT_VALUE_BIT),
                kind: SlotKind::Value,
            }
        } else {
            Self {
                offset: word,
                kind: SlotKind::RawPointer,
            }
        }
    }

    /// Encodes this slot as a slot word.
    #[inline]
    pub const fn encode(self) -> u32 {
        match self.kind {
            SlotKind::Value => self.offset | SLOT_VALUE_BIT,
            SlotKind::RawPointer => self.offset,
        }
    }

    const fn width(self) -> u32 {
        match self.kind {
            SlotKind::Value => 16,
            SlotKind::RawPointer => 8,
        }
    }
}

/// Decoded view of one site entry. Borrows the site table; copying it is cheap.
#[derive(Clone, Copy, Debug)]
pub struct SiteInfo<'a> {
    /// Size of the enclosing function's frame in bytes.
    pub frame_size: u32,
    /// Table index of the function's resume thunk, or 0 if the site cannot suspend.
    pub resume_thunk: u32,
    slot_words: &'a [u32],
}

impl<'a> SiteInfo<'a> {
    /// Number of reference slots live at this site.
    #[inline]
    pub fn slot_count(&self) -> usize {
        self.slot_words.len()
    }

    /// The reference slots live at this site, decoded in place.
    #[inline]
    pub fn slots(&self) -> impl ExactSizeIterator<Item = FrameSlot> + 'a {
        self.slot_words.iter().map(|&w| FrameSlot::decode(w))
    }
}

/// A validated site table of one module.
#[derive(Clone, Copy, Debug)]
pub struct SiteTable<'a> {
    words: &'a [u32],
    sites: u32,
}

impl<'a> SiteTable<'a> {
    /// Validates `words` as a site table (see the module docs for the format).
    /// `words` may be longer than the declared length; extra words are ignored.
    pub fn parse(words: &'a [u32]) -> Result<Self, SiteTableError> {
        if words.len() < SITE_TABLE_HEADER_WORDS {
            return Err(SiteTableError::Truncated {
                declared_words: SITE_TABLE_HEADER_WORDS,
                actual_words: words.len(),
            });
        }
        let version = u32::from_le(words[0]);
        if version != SITE_TABLE_VERSION {
            return Err(SiteTableError::UnsupportedVersion(version));
        }
        let declared = u32::from_le(words[1]) as usize;
        if declared < SITE_TABLE_HEADER_WORDS || declared > words.len() {
            return Err(SiteTableError::Truncated {
                declared_words: declared,
                actual_words: words.len(),
            });
        }
        let words = &words[..declared];
        let sites = u32::from_le(words[2]);
        let lists_start = (sites as usize)
            .checked_mul(SITE_ENTRY_WORDS)
            .and_then(|n| n.checked_add(SITE_TABLE_HEADER_WORDS))
            .filter(|&end| end <= declared)
            .ok_or(SiteTableError::EntriesOutOfBounds {
                sites: sites as usize,
            })?;

        let table = Self { words, sites };
        // Slots of the current list sorted by offset, for the overlap check.
        let mut sorted: Vec<FrameSlot> = Vec::new();
        for site in 0..sites as usize {
            let entry = SITE_TABLE_HEADER_WORDS + site * SITE_ENTRY_WORDS;
            let frame_size = u32::from_le(words[entry]);
            if frame_size == 0
                || frame_size > MAX_FRAME_SIZE
                || !(frame_size as usize).is_multiple_of(FRAME_ALIGN)
            {
                return Err(SiteTableError::BadFrameSize { site, frame_size });
            }
            let list = u32::from_le(words[entry + 2]) as usize;
            if list < lists_start || list >= declared {
                return Err(SiteTableError::SlotListOutOfBounds { site });
            }
            let count = u32::from_le(words[list]) as usize;
            let slots = words
                .get(list + 1..)
                .and_then(|rest| rest.get(..count))
                .ok_or(SiteTableError::SlotListOutOfBounds { site })?;
            for &raw in slots {
                let slot = FrameSlot::decode(u32::from_le(raw));
                let ok = slot.offset >= 8
                    && slot.offset.is_multiple_of(slot.width())
                    && (slot.kind != SlotKind::Value || slot.offset >= 16)
                    && u64::from(slot.offset) + u64::from(slot.width()) <= u64::from(frame_size);
                if !ok {
                    return Err(SiteTableError::BadSlot {
                        site,
                        slot: u32::from_le(raw),
                    });
                }
            }
            if slots.len() > 1 {
                sorted.clear();
                sorted.extend(
                    slots
                        .iter()
                        .map(|&raw| FrameSlot::decode(u32::from_le(raw))),
                );
                sorted.sort_unstable_by_key(|slot| slot.offset);
                for pair in sorted.windows(2) {
                    // Offsets and widths are bounded by `frame_size`, so the sum
                    // cannot overflow.
                    if pair[0].offset + pair[0].width() > pair[1].offset {
                        return Err(SiteTableError::OverlappingSlots {
                            site,
                            first: pair[0].encode(),
                            second: pair[1].encode(),
                        });
                    }
                }
            }
        }
        Ok(table)
    }

    /// Number of sites in the table.
    #[inline]
    pub fn site_count(&self) -> u32 {
        self.sites
    }

    /// The entry for module-local index `index`, or `None` if it is out of range.
    #[inline]
    pub fn site(&self, index: u32) -> Option<SiteInfo<'a>> {
        (index < self.sites).then(|| self.site_unchecked(index))
    }

    /// The entry for module-local index `index`, which must be below
    /// [`Self::site_count`]. Panics otherwise.
    pub fn site_unchecked(&self, index: u32) -> SiteInfo<'a> {
        let words = self.words;
        let entry = SITE_TABLE_HEADER_WORDS + index as usize * SITE_ENTRY_WORDS;
        let list = u32::from_le(words[entry + 2]) as usize;
        let count = u32::from_le(words[list]) as usize;
        SiteInfo {
            frame_size: u32::from_le(words[entry]),
            resume_thunk: u32::from_le(words[entry + 1]),
            slot_words: &words[list + 1..list + 1 + count],
        }
    }
}

/// Description of one site, the input to [`encode_site_table`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteDesc {
    pub frame_size: u32,
    pub resume_thunk: u32,
    pub slots: Vec<FrameSlot>,
}

/// Encodes `sites` in the site table format, sharing identical slot lists.
/// The result is in native word order; on the little-endian targets this crate
/// supports, that is the table's byte format.
pub fn encode_site_table(sites: &[SiteDesc]) -> Vec<u32> {
    let lists_start = SITE_TABLE_HEADER_WORDS + sites.len() * SITE_ENTRY_WORDS;
    let mut lists: Vec<u32> = Vec::new();
    let mut seen: Vec<(Vec<u32>, u32)> = Vec::new();
    let mut entries = Vec::with_capacity(sites.len() * SITE_ENTRY_WORDS);
    for site in sites {
        let encoded: Vec<u32> = site.slots.iter().map(|s| s.encode()).collect();
        let index = if let Some((_, index)) = seen.iter().find(|(e, _)| *e == encoded) {
            *index
        } else {
            let index = u32::try_from(lists_start + lists.len()).expect("site table too large");
            lists.push(u32::try_from(encoded.len()).expect("too many slots"));
            lists.extend_from_slice(&encoded);
            seen.push((encoded, index));
            index
        };
        entries.extend_from_slice(&[site.frame_size, site.resume_thunk, index]);
    }
    let total = u32::try_from(lists_start + lists.len()).expect("site table too large");
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&[
        SITE_TABLE_VERSION,
        total,
        u32::try_from(sites.len()).expect("too many sites"),
    ]);
    out.extend_from_slice(&entries);
    out.extend_from_slice(&lists);
    out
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

    #[test]
    fn encoding_matches_documented_layout() {
        let words = encode_site_table(&[
            SiteDesc {
                frame_size: 48,
                resume_thunk: 7,
                slots: vec![value(16), raw(8)],
            },
            SiteDesc {
                frame_size: 16,
                resume_thunk: 0,
                slots: vec![],
            },
            SiteDesc {
                frame_size: 64,
                resume_thunk: 9,
                slots: vec![value(16), raw(8)],
            },
        ]);
        assert_eq!(
            words,
            vec![
                1, 16, 3, // header: version, length, site count
                48, 7, 12, // site 0
                16, 0, 15, // site 1
                64, 9, 12, // site 2 shares site 0's list
                2, 17, 8, // list at 12: two slots, Value at 16, raw at 8
                0, // list at 15: no slots
            ]
        );
        let table = SiteTable::parse(&words).unwrap();
        let s0 = table.site(0).unwrap();
        assert_eq!((s0.frame_size, s0.resume_thunk), (48, 7));
        assert_eq!(s0.slots().collect::<Vec<_>>(), vec![value(16), raw(8)]);
        assert_eq!(table.site(1).unwrap().slot_count(), 0);
        assert!(table.site(3).is_none());
    }

    #[test]
    fn parse_rejects_malformed_tables() {
        let good = encode_site_table(&[SiteDesc {
            frame_size: 32,
            resume_thunk: 0,
            slots: vec![value(16)],
        }]);
        assert!(SiteTable::parse(&good).is_ok());

        let with = |i: usize, v: u32| {
            let mut w = good.clone();
            w[i] = v;
            SiteTable::parse(&w).unwrap_err()
        };
        assert_eq!(with(0, 2), SiteTableError::UnsupportedVersion(2));
        assert!(matches!(with(1, 99), SiteTableError::Truncated { .. }));
        assert!(matches!(
            with(2, 5),
            SiteTableError::EntriesOutOfBounds { .. }
        ));
        assert!(matches!(with(3, 24), SiteTableError::BadFrameSize { .. }));
        assert!(matches!(with(3, 0), SiteTableError::BadFrameSize { .. }));
        assert!(matches!(
            with(5, 1),
            SiteTableError::SlotListOutOfBounds { .. }
        ));
        assert!(matches!(
            with(6, 3),
            SiteTableError::SlotListOutOfBounds { .. }
        ));
        // Value slot that is misaligned, overlaps the header, or ends past the frame.
        for bad in [value(24).encode(), value(0).encode(), value(32).encode()] {
            assert!(
                matches!(with(7, bad), SiteTableError::BadSlot { .. }),
                "{bad}"
            );
        }
        // Raw slot that is misaligned, overlaps the site id, or ends past the frame.
        for bad in [raw(12).encode(), raw(0).encode(), raw(32).encode()] {
            assert!(
                matches!(with(7, bad), SiteTableError::BadSlot { .. }),
                "{bad}"
            );
        }
        assert!(SiteTable::parse(&good[..2]).is_err());
    }

    #[test]
    fn parse_bounds_the_frame_size() {
        let one = |frame_size| {
            SiteTable::parse(&encode_site_table(&[SiteDesc {
                frame_size,
                resume_thunk: 0,
                slots: vec![],
            }]))
            .map(|_| ())
        };
        assert!(one(MAX_FRAME_SIZE).is_ok());
        for frame_size in [MAX_FRAME_SIZE + 16, 0x8000_0000, 0xFFFF_FFF0] {
            assert_eq!(
                one(frame_size).unwrap_err(),
                SiteTableError::BadFrameSize {
                    site: 0,
                    frame_size
                }
            );
        }
        // A slot at the end of the largest frame is accepted.
        assert!(
            SiteTable::parse(&encode_site_table(&[SiteDesc {
                frame_size: MAX_FRAME_SIZE,
                resume_thunk: 0,
                slots: vec![value(MAX_FRAME_SIZE - 16), raw(8)],
            }]))
            .is_ok()
        );
    }

    #[test]
    fn parse_rejects_overlapping_slots() {
        let parse = |slots: Vec<FrameSlot>| {
            SiteTable::parse(&encode_site_table(&[SiteDesc {
                frame_size: 64,
                resume_thunk: 0,
                slots,
            }]))
            .map(|_| ())
        };
        // Adjacent slots in any order are fine.
        assert!(parse(vec![raw(8), value(16), value(32), raw(48), raw(56)]).is_ok());
        assert!(parse(vec![raw(56), value(32), raw(8), value(16), raw(48)]).is_ok());
        // A raw-pointer slot inside a `Value` slot, in either order.
        for slots in [vec![value(16), raw(24)], vec![raw(24), value(16)]] {
            assert!(matches!(
                parse(slots).unwrap_err(),
                SiteTableError::OverlappingSlots { site: 0, .. }
            ));
        }
        // The same slot twice, and the same offset as both kinds.
        for slots in [
            vec![value(16), value(16)],
            vec![raw(8), raw(8)],
            vec![raw(16), value(16)],
            vec![value(32), raw(8), value(16), raw(40)],
        ] {
            assert!(
                matches!(
                    parse(slots.clone()).unwrap_err(),
                    SiteTableError::OverlappingSlots { .. }
                ),
                "{slots:?}"
            );
        }
    }
}

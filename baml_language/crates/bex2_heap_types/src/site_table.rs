use std::fmt;

pub const SLOT_VALUE_BIT: u32 = 1;

pub const SITE_TABLE_VERSION: u32 = 1;
pub const SITE_TABLE_HEADER_WORDS: usize = 3;
pub const SITE_ENTRY_WORDS: usize = 3;
pub const FRAME_SITE_OFFSET: usize = 0;
pub const FRAME_ALIGN: usize = 16;
pub const INVALID_SITE_ID: u32 = 0;
pub const MAX_FRAME_SIZE: u32 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteTableError {
    Truncated {
        declared_words: usize,
        actual_words: usize,
    },
    UnsupportedVersion(u32),
    EntriesOutOfBounds { sites: usize },
    BadFrameSize { site: usize, frame_size: u32 },
    SlotListOutOfBounds { site: usize },
    BadSlot { site: usize, slot: u32 },
    OverlappingSlots {
        site: usize,
        first: u32,
        second: u32,
    },
    ZeroSiteBase,
    SiteIdOverflow,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Value,
    RawPointer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSlot {
    pub offset: u32,
    pub kind: SlotKind,
}

impl FrameSlot {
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

#[derive(Clone, Copy, Debug)]
pub struct SiteInfo<'a> {
    pub frame_size: u32,
    pub resume_thunk: u32,
    slot_words: &'a [u32],
}

impl<'a> SiteInfo<'a> {
    #[inline]
    pub fn slot_count(&self) -> usize {
        self.slot_words.len()
    }

    #[inline]
    pub fn slots(&self) -> impl ExactSizeIterator<Item = FrameSlot> + 'a {
        self.slot_words.iter().map(|&w| FrameSlot::decode(w))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SiteTable<'a> {
    words: &'a [u32],
    sites: u32,
}

impl<'a> SiteTable<'a> {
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

    #[inline]
    pub fn site_count(&self) -> u32 {
        self.sites
    }

    #[inline]
    pub fn site(&self, index: u32) -> Option<SiteInfo<'a>> {
        (index < self.sites).then(|| self.site_unchecked(index))
    }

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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteDesc {
    pub frame_size: u32,
    pub resume_thunk: u32,
    pub slots: Vec<FrameSlot>,
}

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
                1, 16, 3,
                48, 7, 12,
                16, 0, 15,
                64, 9, 12,
                2, 17, 8,
                0,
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
        for bad in [value(24).encode(), value(0).encode(), value(32).encode()] {
            assert!(
                matches!(with(7, bad), SiteTableError::BadSlot { .. }),
                "{bad}"
            );
        }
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
        assert!(parse(vec![raw(8), value(16), value(32), raw(48), raw(56)]).is_ok());
        assert!(parse(vec![raw(56), value(32), raw(8), value(16), raw(48)]).is_ok());
        for slots in [vec![value(16), raw(24)], vec![raw(24), value(16)]] {
            assert!(matches!(
                parse(slots).unwrap_err(),
                SiteTableError::OverlappingSlots { site: 0, .. }
            ));
        }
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

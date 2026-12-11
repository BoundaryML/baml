//! The site table: per-site frame size, resume thunk, and reference map.
//!
//! The runtime reads this table to walk task stacks (root scanning) and to
//! resume suspended frames. The format is the one the runtime defines in
//! `bex2_heap::frames` (see `WASM_BACKEND.md`, "Sites"); [`encode_site_table`]
//! produces it byte for byte, including the sharing of identical slot lists.
//!
//! # Encoding (version 1)
//!
//! A sequence of little-endian `u32` words:
//!
//! | Words | Contents |
//! |---|---|
//! | 0 | version, `1` |
//! | 1 | `L`, total length of the table in words, header included |
//! | 2 | `N`, number of sites |
//! | 3 .. 3+3N | site entries of three words; entry `i` is the site with local index `i` |
//! | 3+3N .. L | slot lists |
//!
//! A site entry holds the frame size in bytes (a multiple of 16, at least 16),
//! the absolute table index of the resume thunk (0 if the site cannot
//! suspend), and the word index of its slot list. A slot list is a count `C`
//! followed by `C` slot words. A slot word is the byte offset of a reference
//! slot from the frame pointer with bit 0 set for a 16-byte `Value` and clear
//! for an 8-byte raw pointer word (pointer in the low four bytes). Sites with
//! the same slot words share one list; lists appear in order of first use.
//!
//! Site id `site_base + i` is described by entry `i`; the site base is not
//! part of the table.

use crate::util::to_u32;

/// The kind of a reference slot in a frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    /// A 16-byte `Value` (header, payload).
    Value,
    /// An 8-byte word whose low four bytes are a heap pointer (or 0).
    RawPtr,
}

/// A frame slot that holds a heap reference at a site.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RefSlot {
    /// Byte offset from the frame pointer `my`.
    pub offset: u32,
    /// What the slot holds.
    pub kind: RefKind,
}

impl RefSlot {
    /// The slot word: the offset with bit 0 set for a `Value`.
    pub fn encode(self) -> u32 {
        match self.kind {
            RefKind::Value => self.offset | 1,
            RefKind::RawPtr => self.offset,
        }
    }

    fn decode(w: u32) -> Self {
        RefSlot {
            offset: w & !1,
            kind: if w & 1 == 1 {
                RefKind::Value
            } else {
                RefKind::RawPtr
            },
        }
    }
}

/// What the runtime needs to know about one site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteEntry {
    /// The enclosing function's frame size.
    pub frame_size: u32,
    /// The function's resume thunk's absolute table index, 0 if the site
    /// cannot suspend.
    pub thunk_table_index: u32,
    /// The reference slots live at this site, in encoding order.
    pub refs: Vec<RefSlot>,
}

/// Version word written by [`encode_site_table`].
pub const SITE_TABLE_VERSION: u32 = 1;
const HEADER_WORDS: usize = 3;
const ENTRY_WORDS: usize = 3;

/// Encodes a site table as words, sharing identical slot lists.
pub fn encode_site_table_words(entries: &[SiteEntry]) -> Vec<u32> {
    let lists_start = HEADER_WORDS + entries.len() * ENTRY_WORDS;
    let mut lists: Vec<u32> = Vec::new();
    let mut seen: Vec<(Vec<u32>, u32)> = Vec::new();
    let mut words = Vec::with_capacity(lists_start);
    words.extend([SITE_TABLE_VERSION, 0, to_u32(entries.len())]);
    for e in entries {
        let encoded: Vec<u32> = e.refs.iter().map(|r| r.encode()).collect();
        let index = if let Some((_, i)) = seen.iter().find(|(s, _)| *s == encoded) {
            *i
        } else {
            let i = to_u32(lists_start + lists.len());
            lists.push(to_u32(encoded.len()));
            lists.extend_from_slice(&encoded);
            seen.push((encoded, i));
            i
        };
        words.extend([e.frame_size, e.thunk_table_index, index]);
    }
    words.extend_from_slice(&lists);
    words[1] = to_u32(words.len());
    words
}

/// Encodes a site table as little-endian bytes.
pub fn encode_site_table(entries: &[SiteEntry]) -> Vec<u8> {
    encode_site_table_words(entries)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect()
}

/// A malformed site table.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SiteTableError {
    /// The table ends before a word it needs.
    #[error("site table truncated")]
    Truncated,
    /// The version word is not [`SITE_TABLE_VERSION`].
    #[error("unsupported site table version {0}")]
    Version(u32),
}

/// Decodes a table written by [`encode_site_table`] into its entries.
pub fn decode_site_table(bytes: &[u8]) -> Result<Vec<SiteEntry>, SiteTableError> {
    let word = |i: usize| -> Result<u32, SiteTableError> {
        let b = bytes
            .get(i * 4..i * 4 + 4)
            .ok_or(SiteTableError::Truncated)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let version = word(0)?;
    if version != SITE_TABLE_VERSION {
        return Err(SiteTableError::Version(version));
    }
    let len = word(1)? as usize;
    if bytes.len() < len * 4 {
        return Err(SiteTableError::Truncated);
    }
    let n = word(2)? as usize;
    let mut entries = Vec::with_capacity(n);
    for i in 0..n {
        let at = HEADER_WORDS + i * ENTRY_WORDS;
        let list = word(at + 2)? as usize;
        let c = word(list)? as usize;
        let mut refs = Vec::with_capacity(c);
        for j in 0..c {
            refs.push(RefSlot::decode(word(list + 1 + j)?));
        }
        entries.push(SiteEntry {
            frame_size: word(at)?,
            thunk_table_index: word(at + 1)?,
            refs,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(o: u32) -> RefSlot {
        RefSlot {
            offset: o,
            kind: RefKind::Value,
        }
    }
    fn raw(o: u32) -> RefSlot {
        RefSlot {
            offset: o,
            kind: RefKind::RawPtr,
        }
    }

    /// Golden vector from `bex2_heap::frames` test
    /// `encoding_matches_documented_layout`.
    #[test]
    fn matches_runtime_encoder() {
        let entries = vec![
            SiteEntry {
                frame_size: 48,
                thunk_table_index: 7,
                refs: vec![value(16), raw(8)],
            },
            SiteEntry {
                frame_size: 16,
                thunk_table_index: 0,
                refs: vec![],
            },
            SiteEntry {
                frame_size: 64,
                thunk_table_index: 9,
                refs: vec![value(16), raw(8)],
            },
        ];
        let words = encode_site_table_words(&entries);
        assert_eq!(
            words,
            vec![
                1, 16, 3, // header
                48, 7, 12, // site 0
                16, 0, 15, // site 1
                64, 9, 12, // site 2 shares site 0's list
                2, 17, 8, // list at 12
                0, // list at 15
            ]
        );
        let bytes = encode_site_table(&entries);
        assert_eq!(decode_site_table(&bytes), Ok(entries));
        assert_eq!(
            decode_site_table(&bytes[..10]),
            Err(SiteTableError::Truncated)
        );
    }

    /// Golden vector from `bex2_heap::encode_site_table` for an empty table
    /// and for a single site with one `Value` slot.
    #[test]
    fn matches_runtime_encoder_small() {
        assert_eq!(encode_site_table_words(&[]), vec![1, 3, 0]);
        assert_eq!(
            encode_site_table_words(&[SiteEntry {
                frame_size: 32,
                thunk_table_index: 0,
                refs: vec![value(16)],
            }]),
            vec![1, 8, 1, 32, 0, 6, 1, 17]
        );
    }
}

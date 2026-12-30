//! Site table encoder: per-site frame size, resume thunk, and GC reference map.
//!
//! Matches `bex2_heap_types::site_table` byte for byte, using `FxHashMap` for
//! `O(S)` slot-list deduplication and optional `FuncId` tracking so relocatable
//! `.o` output attaches `R_WASM_TABLE_INDEX_I32` directly to each site's
//! `thunk_table_index` word.

use rustc_hash::FxHashMap;

use crate::{ir::FuncId, util::to_u32};

/// Kind of a reference slot in a frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// A 16-byte `Value` (`header`, `payload`).
    Value,
    /// An 8-byte word whose low 4 bytes hold a heap pointer (or 0).
    RawPtr,
}

/// A frame slot that holds a heap reference at a safepoint site.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RefSlot {
    pub offset: u32,
    pub kind: RefKind,
}

impl RefSlot {
    pub fn encode(self) -> u32 {
        match self.kind {
            RefKind::Value => self.offset | 1,
            RefKind::RawPtr => self.offset,
        }
    }

    fn decode(w: u32) -> Self {
        Self {
            offset: w & !1,
            kind: if w & 1 == 1 {
                RefKind::Value
            } else {
                RefKind::RawPtr
            },
        }
    }
}

/// Metadata for one safepoint site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteEntry {
    pub frame_size: u32,
    /// Index of the resume thunk in the function table, or `0` if there is none
    /// or the word is patched later: by an `R_WASM_TABLE_INDEX_I32` relocation
    /// in `.o` mode, by `ModuleBuilder::finish_scion` in scion mode.
    pub thunk_table_index: u32,
    /// The resume thunk's `FuncId`, which the `thunk_table_index` word is
    /// patched with.
    pub thunk_func: Option<FuncId>,
    pub refs: Vec<RefSlot>,
}

/// Version word written by [`encode_site_table`].
pub const SITE_TABLE_VERSION: u32 = 1;
const HEADER_WORDS: usize = 3;
const ENTRY_WORDS: usize = 3;

/// Encodes a site table as `u32` words with `O(S)` hash-map deduplication of
/// identical slot lists, plus `(byte_offset, thunk_func)` pairs for relocatable
/// `.o` emission.
pub fn encode_site_table_with_relocs(entries: &[SiteEntry]) -> (Vec<u8>, Vec<(u32, FuncId)>) {
    let lists_start = HEADER_WORDS + entries.len() * ENTRY_WORDS;
    let mut lists: Vec<u32> = Vec::new();
    let mut seen: FxHashMap<Vec<u32>, u32> = FxHashMap::default();
    let mut words = Vec::with_capacity(lists_start);
    let mut relocs = Vec::new();
    words.extend([SITE_TABLE_VERSION, 0, to_u32(entries.len())]);

    for (idx, e) in entries.iter().enumerate() {
        let encoded: Vec<u32> = e.refs.iter().map(|r| r.encode()).collect();
        let list_word_idx = *seen.entry(encoded).or_insert_with_key(|enc| {
            let word_idx = to_u32(lists_start + lists.len());
            lists.push(to_u32(enc.len()));
            lists.extend_from_slice(enc);
            word_idx
        });
        if let Some(thunk_fn) = e.thunk_func {
            let thunk_word_offset = HEADER_WORDS + idx * ENTRY_WORDS + 1;
            relocs.push((to_u32(thunk_word_offset * 4), thunk_fn));
        }
        words.extend([e.frame_size, e.thunk_table_index, list_word_idx]);
    }

    words.extend_from_slice(&lists);
    words[1] = to_u32(words.len());
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    (bytes, relocs)
}

/// Encodes a site table as `u32` words.
pub fn encode_site_table_words(entries: &[SiteEntry]) -> Vec<u32> {
    let (bytes, _) = encode_site_table_with_relocs(entries);
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect()
}

/// Encodes a site table as little-endian bytes.
pub fn encode_site_table(entries: &[SiteEntry]) -> Vec<u8> {
    encode_site_table_with_relocs(entries).0
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SiteTableError {
    #[error("site table truncated")]
    Truncated,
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
            thunk_func: None,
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

    #[test]
    fn matches_runtime_encoder() {
        let entries = vec![
            SiteEntry {
                frame_size: 48,
                thunk_table_index: 7,
                thunk_func: None,
                refs: vec![value(16), raw(8)],
            },
            SiteEntry {
                frame_size: 16,
                thunk_table_index: 0,
                thunk_func: None,
                refs: vec![],
            },
            SiteEntry {
                frame_size: 64,
                thunk_table_index: 9,
                thunk_func: None,
                refs: vec![value(16), raw(8)],
            },
        ];
        assert_eq!(
            encode_site_table_words(&entries),
            vec![1, 16, 3, 48, 7, 12, 16, 0, 15, 64, 9, 12, 2, 17, 8, 0]
        );
        let bytes = encode_site_table(&entries);
        assert_eq!(decode_site_table(&bytes), Ok(entries));
        assert_eq!(
            decode_site_table(&bytes[..10]),
            Err(SiteTableError::Truncated)
        );
    }
}

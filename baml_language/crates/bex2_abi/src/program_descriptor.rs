//! Word indices of the wasm program descriptor.
//!
//! A wasm program module exports an immutable `i32` global named
//! [`PROGRAM_DESCRIPTOR_EXPORT`] that holds the address of a descriptor in its
//! static data: a sequence of little-endian `u32` words that tells the runtime
//! everything it needs to register the module (see `WASM_BACKEND.md`, "Program
//! descriptor"). Addresses are absolute linear-memory addresses; 0 means
//! "absent" where the field allows it.

pub const PROGRAM_DESCRIPTOR_EXPORT: &str = "BAML_PROGRAM";

pub const PROGRAM_DESCRIPTOR_VERSION: u32 = 1;

pub const PD_VERSION: usize = 0;
pub const PD_STATIC_META_ADDR: usize = 1;
pub const PD_STATIC_META_LEN: usize = 2;
/// Address of the function-pointer array: 8-byte slots, table index in the
/// low 4 bytes.
pub const PD_FN_PTRS_ADDR: usize = 3;
pub const PD_FN_PTRS_COUNT: usize = 4;
pub const PD_STATIC_TABLES_ADDR: usize = 5;
pub const PD_SITE_TABLE_ADDR: usize = 6;
pub const PD_SITE_BASE: usize = 7;
pub const PD_SITE_COUNT: usize = 8;
/// Table index of the init trampoline (`TrampolineFn` type), 0 if none.
pub const PD_INIT_TRAMPOLINE: usize = 9;
pub const PD_EXPORT_TABLE_ADDR: usize = 10;
pub const PD_PACK_DISPATCH_ADDR: usize = 11;
pub const PD_GLOBAL_COUNT: usize = 12;
pub const PD_DATA_BASE: usize = 13;
pub const PD_DATA_LEN: usize = 14;
pub const PD_TABLE_BASE: usize = 15;
pub const PD_TABLE_LEN: usize = 16;
pub const PROGRAM_DESCRIPTOR_WORDS: usize = 17;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProgramDescriptor {
    pub version: u32,
    pub static_meta_addr: u32,
    pub static_meta_len: u32,
    pub fn_ptrs_addr: u32,
    pub fn_ptrs_count: u32,
    pub static_tables_addr: u32,
    pub site_table_addr: u32,
    pub site_base: u32,
    pub site_count: u32,
    pub init_trampoline: u32,
    pub export_table_addr: u32,
    pub pack_dispatch_addr: u32,
    pub global_count: u32,
    pub data_base: u32,
    pub data_len: u32,
    pub table_base: u32,
    pub table_len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorError {
    UnknownVersion(u32),
    Truncated { needed: usize, got: usize },
}

impl core::fmt::Display for DescriptorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownVersion(v) => write!(f, "unknown program descriptor version {v}"),
            Self::Truncated { needed, got } => {
                write!(
                    f,
                    "program descriptor has {got} words, version needs {needed}"
                )
            }
        }
    }
}

impl ProgramDescriptor {
    pub fn from_words(words: &[u32]) -> Result<Self, DescriptorError> {
        let version = *words
            .first()
            .ok_or(DescriptorError::Truncated { needed: 1, got: 0 })?;
        Self::check_version(version)?;
        let w: &[u32; PROGRAM_DESCRIPTOR_WORDS] =
            words.first_chunk().ok_or(DescriptorError::Truncated {
                needed: PROGRAM_DESCRIPTOR_WORDS,
                got: words.len(),
            })?;
        Ok(Self {
            version,
            static_meta_addr: w[PD_STATIC_META_ADDR],
            static_meta_len: w[PD_STATIC_META_LEN],
            fn_ptrs_addr: w[PD_FN_PTRS_ADDR],
            fn_ptrs_count: w[PD_FN_PTRS_COUNT],
            static_tables_addr: w[PD_STATIC_TABLES_ADDR],
            site_table_addr: w[PD_SITE_TABLE_ADDR],
            site_base: w[PD_SITE_BASE],
            site_count: w[PD_SITE_COUNT],
            init_trampoline: w[PD_INIT_TRAMPOLINE],
            export_table_addr: w[PD_EXPORT_TABLE_ADDR],
            pack_dispatch_addr: w[PD_PACK_DISPATCH_ADDR],
            global_count: w[PD_GLOBAL_COUNT],
            data_base: w[PD_DATA_BASE],
            data_len: w[PD_DATA_LEN],
            table_base: w[PD_TABLE_BASE],
            table_len: w[PD_TABLE_LEN],
        })
    }

    const fn check_version(version: u32) -> Result<(), DescriptorError> {
        if version == PROGRAM_DESCRIPTOR_VERSION {
            Ok(())
        } else {
            Err(DescriptorError::UnknownVersion(version))
        }
    }

    /// Reads the descriptor at `addr` in the current address space.
    ///
    /// # Safety
    ///
    /// `addr` must point to a descriptor in readable memory.
    ///
    /// # Errors
    ///
    /// As for [`Self::from_words`].
    pub unsafe fn read(addr: *const u32) -> Result<Self, DescriptorError> {
        // SAFETY: the caller guarantees the version word is readable.
        let version = unsafe { addr.read_unaligned() };
        Self::check_version(version)?;
        // SAFETY: a descriptor of this version has this many words.
        let words = unsafe { core::slice::from_raw_parts(addr, PROGRAM_DESCRIPTOR_WORDS) };
        Self::from_words(words)
    }
}

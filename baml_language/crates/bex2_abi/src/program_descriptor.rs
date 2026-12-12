//! Word indices of the wasm program descriptor.
//!
//! A wasm program module exports an immutable `i32` global named
//! [`PROGRAM_DESCRIPTOR_EXPORT`] that holds the address of a descriptor in its
//! static data: a sequence of little-endian `u32` words that tells the runtime
//! everything it needs to register the module (see `WASM_BACKEND.md`, "Program
//! descriptor"). Addresses are absolute linear-memory addresses; 0 means
//! "absent" where the field allows it.

/// Name of the exported global holding the descriptor's address.
pub const PROGRAM_DESCRIPTOR_EXPORT: &str = "BAML_PROGRAM";

/// Value of word [`PD_VERSION`] for a version 1 descriptor.
pub const PROGRAM_DESCRIPTOR_VERSION: u32 = 1;
/// Value of word [`PD_VERSION`] for a version 2 descriptor, which appends the
/// words from [`PD_FLAGS`] on.
pub const PROGRAM_DESCRIPTOR_VERSION_2: u32 = 2;

/// Descriptor format version, [`PROGRAM_DESCRIPTOR_VERSION`].
pub const PD_VERSION: usize = 0;
/// Address of the Borsh-encoded `StaticProgramMetadata`.
pub const PD_STATIC_META_ADDR: usize = 1;
/// Length of the static metadata in bytes.
pub const PD_STATIC_META_LEN: usize = 2;
/// Address of the function-pointer array: 8-byte slots, table index in the
/// low 4 bytes.
pub const PD_FN_PTRS_ADDR: usize = 3;
/// Number of entries in the function-pointer array.
pub const PD_FN_PTRS_COUNT: usize = 4;
/// Address of the `StaticRuntimeTables` structure.
pub const PD_STATIC_TABLES_ADDR: usize = 5;
/// Address of the site table.
pub const PD_SITE_TABLE_ADDR: usize = 6;
/// The module's `site_base`.
pub const PD_SITE_BASE: usize = 7;
/// Number of sites in the module.
pub const PD_SITE_COUNT: usize = 8;
/// Table index of the init trampoline (`TrampolineFn` type), 0 if none.
pub const PD_INIT_TRAMPOLINE: usize = 9;
/// Address of the `ExportTable`, 0 if none.
pub const PD_EXPORT_TABLE_ADDR: usize = 10;
/// Address of the `PackDispatch` table, 0 if none.
pub const PD_PACK_DISPATCH_ADDR: usize = 11;
/// Number of global slots the program uses.
pub const PD_GLOBAL_COUNT: usize = 12;
/// The module's `data_base`.
pub const PD_DATA_BASE: usize = 13;
/// Length of the module's static data in bytes.
pub const PD_DATA_LEN: usize = 14;
/// The module's `table_base`.
pub const PD_TABLE_BASE: usize = 15;
/// Number of table slots the module uses.
pub const PD_TABLE_LEN: usize = 16;
/// Number of words in a version 1 descriptor.
pub const PROGRAM_DESCRIPTOR_WORDS: usize = 17;

// Version 2 appends the following words. A version 2 descriptor starts with
// the 17 words of version 1, unchanged.

/// Flags: [`PD_FLAG_DYNAMIC`], [`PD_FLAG_CAN_COMPILE`].
pub const PD_FLAGS: usize = 17;
/// Address of the Borsh-encoded `StaticLinkKeys`.
pub const PD_LINK_KEYS_ADDR: usize = 18;
/// Length of the link keys in bytes.
pub const PD_LINK_KEYS_LEN: usize = 19;
/// Runtime package id of the module's own package: the root package of a
/// static program, the new package of a dynamic module.
pub const PD_PACKAGE_ID: usize = 20;
/// First runtime `TypeDefId` of the declarations the module defines.
pub const PD_TYPE_DEF_BASE: usize = 21;
/// Number of `TypeDefId`s the module defines.
pub const PD_TYPE_DEF_COUNT: usize = 22;
/// First global slot the module defines.
pub const PD_GLOBAL_BASE: usize = 23;
/// Number of global slots the module defines.
pub const PD_GLOBAL_DEF_COUNT: usize = 24;
/// First index of the module's static types in the runtime's type index
/// space (the `ty_idx` compiled code passes to `baml_rt_eval_type_template`).
pub const PD_TYPE_INDEX_BASE: usize = 25;
/// Number of static types of the module.
pub const PD_TYPE_INDEX_COUNT: usize = 26;
/// Address of the LZ4-compressed host image, 0 if the module carries none.
pub const PD_HOST_IMAGE_ADDR: usize = 27;
/// Length of the host image in bytes.
pub const PD_HOST_IMAGE_LEN: usize = 28;
/// Number of words in a version 2 descriptor.
pub const PROGRAM_DESCRIPTOR_V2_WORDS: usize = 29;

/// [`PD_FLAGS`] bit: the module is a dynamically loaded package that binds
/// to an already registered program.
pub const PD_FLAG_DYNAMIC: u32 = 1;
/// [`PD_FLAGS`] bit: the module carries a host image and can compile
/// packages at run time.
pub const PD_FLAG_CAN_COMPILE: u32 = 2;

/// A decoded program descriptor of either version. Fields that version 1 does
/// not have are zero.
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
    pub flags: u32,
    pub link_keys_addr: u32,
    pub link_keys_len: u32,
    pub package_id: u32,
    pub type_def_base: u32,
    pub type_def_count: u32,
    pub global_base: u32,
    pub global_def_count: u32,
    pub type_index_base: u32,
    pub type_index_count: u32,
    pub host_image_addr: u32,
    pub host_image_len: u32,
}

/// Why a descriptor could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescriptorError {
    /// The version word is neither 1 nor 2.
    UnknownVersion(u32),
    /// Fewer words than the version requires.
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
    /// Number of words the descriptor of `version` has, if the version is known.
    pub const fn words_for(version: u32) -> Option<usize> {
        match version {
            PROGRAM_DESCRIPTOR_VERSION => Some(PROGRAM_DESCRIPTOR_WORDS),
            PROGRAM_DESCRIPTOR_VERSION_2 => Some(PROGRAM_DESCRIPTOR_V2_WORDS),
            _ => None,
        }
    }

    /// Decodes a descriptor from its words (at least as many as its version
    /// has; extra words are ignored).
    ///
    /// # Errors
    ///
    /// An unknown version or too few words.
    pub fn from_words(words: &[u32]) -> Result<Self, DescriptorError> {
        let version = *words
            .first()
            .ok_or(DescriptorError::Truncated { needed: 1, got: 0 })?;
        let needed = Self::words_for(version).ok_or(DescriptorError::UnknownVersion(version))?;
        if words.len() < needed {
            return Err(DescriptorError::Truncated {
                needed,
                got: words.len(),
            });
        }
        let w = |i: usize| words.get(i).copied().filter(|_| i < needed).unwrap_or(0);
        Ok(Self {
            version,
            static_meta_addr: w(PD_STATIC_META_ADDR),
            static_meta_len: w(PD_STATIC_META_LEN),
            fn_ptrs_addr: w(PD_FN_PTRS_ADDR),
            fn_ptrs_count: w(PD_FN_PTRS_COUNT),
            static_tables_addr: w(PD_STATIC_TABLES_ADDR),
            site_table_addr: w(PD_SITE_TABLE_ADDR),
            site_base: w(PD_SITE_BASE),
            site_count: w(PD_SITE_COUNT),
            init_trampoline: w(PD_INIT_TRAMPOLINE),
            export_table_addr: w(PD_EXPORT_TABLE_ADDR),
            pack_dispatch_addr: w(PD_PACK_DISPATCH_ADDR),
            global_count: w(PD_GLOBAL_COUNT),
            data_base: w(PD_DATA_BASE),
            data_len: w(PD_DATA_LEN),
            table_base: w(PD_TABLE_BASE),
            table_len: w(PD_TABLE_LEN),
            flags: w(PD_FLAGS),
            link_keys_addr: w(PD_LINK_KEYS_ADDR),
            link_keys_len: w(PD_LINK_KEYS_LEN),
            package_id: w(PD_PACKAGE_ID),
            type_def_base: w(PD_TYPE_DEF_BASE),
            type_def_count: w(PD_TYPE_DEF_COUNT),
            global_base: w(PD_GLOBAL_BASE),
            global_def_count: w(PD_GLOBAL_DEF_COUNT),
            type_index_base: w(PD_TYPE_INDEX_BASE),
            type_index_count: w(PD_TYPE_INDEX_COUNT),
            host_image_addr: w(PD_HOST_IMAGE_ADDR),
            host_image_len: w(PD_HOST_IMAGE_LEN),
        })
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
        let needed = Self::words_for(version).ok_or(DescriptorError::UnknownVersion(version))?;
        // SAFETY: the version says how many words follow.
        let words = unsafe { core::slice::from_raw_parts(addr, needed) };
        Self::from_words(words)
    }

    /// Whether the module is a dynamically loaded package.
    pub const fn is_dynamic(&self) -> bool {
        self.flags & PD_FLAG_DYNAMIC != 0
    }
}

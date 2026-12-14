//! The bex2 runtime module for `wasm32-unknown-unknown`.
//!
//! Built as a `cdylib` for wasm32, this crate is `runtime.wasm`: it links the
//! runtime crates (`bex2_heap`, `bex2_scheduler`, `bex2_runtime`), the host
//! bindings and virtual file system (`baml_native_rt`), and every `std_*`
//! crate, and defines the entry points the host calls on top of
//! `bex2_runtime::embed`. `WASM_BACKEND.md` ("Host interface") lists every
//! export and import with its signature; `js/loader.mjs` is the host side.
//!
//! On other targets the crate is empty, so native workspace builds and tests
//! are unaffected.

pub mod class_slots;
#[cfg(target_family = "wasm")]
mod exports;

/// Program descriptor words (see `WASM_BACKEND.md`, "Program descriptor").
pub mod descriptor {
    /// Descriptor format version.
    pub const VERSION: u32 = 1;
    /// Number of `u32` words in a version-1 descriptor.
    pub const WORDS: usize = 17;
    /// Word index of the format version.
    pub const W_VERSION: usize = 0;
    /// Word index of the static metadata address.
    pub const W_META_PTR: usize = 1;
    /// Word index of the static metadata length.
    pub const W_META_LEN: usize = 2;
    /// Word index of the function-pointer array address (8-byte slots).
    pub const W_FN_PTRS: usize = 3;
    /// Word index of the function-pointer count.
    pub const W_FN_PTR_COUNT: usize = 4;
    /// Word index of the `StaticRuntimeTables` address.
    pub const W_TABLES: usize = 5;
    /// Word index of the site table address.
    pub const W_SITE_TABLE: usize = 6;
    /// Word index of `site_base`.
    pub const W_SITE_BASE: usize = 7;
    /// Word index of the number of sites.
    pub const W_SITE_COUNT: usize = 8;
    /// Word index of the init trampoline's table index.
    pub const W_INIT: usize = 9;
    /// Word index of the export table address.
    pub const W_EXPORT_TABLE: usize = 10;
    /// Word index of the pack dispatch table address.
    pub const W_PACK_DISPATCH: usize = 11;
    /// Word index of the number of global slots.
    pub const W_GLOBAL_COUNT: usize = 12;
    /// Word index of `data_base`.
    pub const W_DATA_BASE: usize = 13;
    /// Word index of the data length.
    pub const W_DATA_LEN: usize = 14;
    /// Word index of `table_base`.
    pub const W_TABLE_BASE: usize = 15;
    /// Word index of the number of table slots.
    pub const W_TABLE_LEN: usize = 16;
}

/// Return codes of the host entry points.
pub mod status {
    /// Success.
    pub const OK: i32 = 0;
    /// The call is still running (`baml_wasm_poll`).
    pub const PENDING: i32 = 0;
    /// The call finished (`baml_wasm_poll`).
    pub const DONE: i32 = 1;
    /// The driver returned with tasks still ready (`baml_wasm_tick`).
    pub const YIELDED: i32 = 1;
    /// Unknown handle.
    pub const NOT_FOUND: i32 = -1;
    /// Invalid argument, configuration, or descriptor; see `baml_wasm_last_error`.
    pub const INVALID: i32 = -6;
    /// The entry point was called in the wrong state (for example a second
    /// program registration, or a call before registration).
    pub const BUSY: i32 = -7;
    /// The runtime could not allocate a result buffer.
    pub const NO_MEMORY: i32 = -9;
}

#[cfg(test)]
mod tests {
    /// The descriptor word indices match `bex2_abi::program_descriptor`, which
    /// the compiler uses to write descriptors.
    #[test]
    fn descriptor_words_match_the_abi() {
        use super::descriptor as d;
        assert_eq!(d::VERSION, bex2_abi::PROGRAM_DESCRIPTOR_VERSION);
        assert_eq!(d::WORDS, bex2_abi::PROGRAM_DESCRIPTOR_WORDS);
        let pairs = [
            (d::W_VERSION, bex2_abi::PD_VERSION),
            (d::W_META_PTR, bex2_abi::PD_STATIC_META_ADDR),
            (d::W_META_LEN, bex2_abi::PD_STATIC_META_LEN),
            (d::W_FN_PTRS, bex2_abi::PD_FN_PTRS_ADDR),
            (d::W_FN_PTR_COUNT, bex2_abi::PD_FN_PTRS_COUNT),
            (d::W_TABLES, bex2_abi::PD_STATIC_TABLES_ADDR),
            (d::W_SITE_TABLE, bex2_abi::PD_SITE_TABLE_ADDR),
            (d::W_SITE_BASE, bex2_abi::PD_SITE_BASE),
            (d::W_SITE_COUNT, bex2_abi::PD_SITE_COUNT),
            (d::W_INIT, bex2_abi::PD_INIT_TRAMPOLINE),
            (d::W_EXPORT_TABLE, bex2_abi::PD_EXPORT_TABLE_ADDR),
            (d::W_PACK_DISPATCH, bex2_abi::PD_PACK_DISPATCH_ADDR),
            (d::W_GLOBAL_COUNT, bex2_abi::PD_GLOBAL_COUNT),
            (d::W_DATA_BASE, bex2_abi::PD_DATA_BASE),
            (d::W_DATA_LEN, bex2_abi::PD_DATA_LEN),
            (d::W_TABLE_BASE, bex2_abi::PD_TABLE_BASE),
            (d::W_TABLE_LEN, bex2_abi::PD_TABLE_LEN),
        ];
        for (mine, abi) in pairs {
            assert_eq!(mine, abi);
        }
    }
}

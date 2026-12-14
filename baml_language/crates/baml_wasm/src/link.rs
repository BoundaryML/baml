//! The static module linker for `baml pack`.
//!
//! [`link`] merges a program module (the emitter's output) into the runtime
//! module (rustc's `cdylib` output) and removes code that the result cannot
//! reach, producing one module. It is a pure function of its inputs.
//!
//! The program module contains absolute addresses and table indices, so the
//! bases it is compiled against must come from the runtime module first:
//! [`RuntimeModuleInfo::parse`] reads the runtime module and returns the
//! [`ModuleBases`](crate::ModuleBases) for a statically linked program, the
//! runtime's exported functions and globals (to type-check the program's
//! imports), and the memory and table sizes.
//!
//! Linking:
//!
//! 1. Every program import is resolved by name against the runtime's
//!    exports and type-checked. All problems are reported together
//!    ([`LinkError::Imports`]).
//! 2. The program's functions are appended after the runtime's; every index
//!    in its code, element and data segments, globals, and exports is
//!    rewritten. A program import of a runtime function becomes a direct
//!    reference to that function.
//! 3. The memory and table grow to cover the program's data and element
//!    segments, which are appended at their absolute offsets after a check
//!    that they lie past everything the runtime owns.
//! 4. The export section keeps only what [`ExportFilter`] selects.
//! 5. Tree shaking keeps the functions reachable from the kept exports, the
//!    start function, and the table, and removes the rest, together with
//!    unused imports, globals, and types (see [`TableRoots`] for which table
//!    slots are roots). With relocation information, the runtime's static
//!    data is shaken too: data symbols nothing live refers to are zeroed and
//!    the data segments are split so that zero runs are not stored.
//! 6. Custom sections are dropped or kept by [`LinkOptions`]; a kept `name`
//!    section is rewritten to the new indices.

mod info;
mod merge;
mod parse;
mod relocs;
mod report;

use std::fmt;

pub use info::{
    FuncSig, GlobalSig, RuntimeImportMismatch, RuntimeModuleInfo, check_runtime_imports,
    format_import_mismatches, runtime_import_signature,
};
pub use merge::{link, link_with_report};
pub use relocs::WEAK_MARKER;
pub use report::{DataEntry, FuncEntry, LinkReport, Node, Reason};

/// Which input a problem was found in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// The runtime module.
    Runtime,
    /// The program module.
    Program,
}

impl fmt::Display for Which {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Which::Runtime => "runtime module",
            Which::Program => "program module",
        })
    }
}

/// Selects the exports the linked module keeps. An export of either input is
/// kept if its name is in `names` or starts with one of `prefixes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFilter {
    /// Exact export names to keep. Each must be exported by one of the
    /// inputs, or linking fails with [`LinkError::MissingExport`].
    pub names: Vec<String>,
    /// Export-name prefixes to keep.
    pub prefixes: Vec<String>,
}

/// Prefix of the runtime's *feature exports*. Each keeps an optional
/// runtime subsystem in a linked module (through [`WEAK_MARKER`] references)
/// and does nothing a host needs when called. [`ExportFilter::default`]
/// keeps them all; `baml pack` keeps only those the program needs.
pub const FEATURE_PREFIX: &str = "baml_feature_";

impl Default for ExportFilter {
    /// Keeps what a host needs: `memory`, `__indirect_function_table`, the
    /// program's `BAML_PROGRAM` descriptor global, every export whose name
    /// starts with `baml_wasm_` (the host entry points), and every feature
    /// export ([`FEATURE_PREFIX`]).
    fn default() -> Self {
        ExportFilter {
            names: vec![
                "memory".into(),
                "__indirect_function_table".into(),
                "BAML_PROGRAM".into(),
            ],
            prefixes: vec!["baml_wasm_".into(), FEATURE_PREFIX.into()],
        }
    }
}

impl ExportFilter {
    /// [`ExportFilter::default`] plus what a module instantiated at run time
    /// (`reflect.Package.compile`) imports from the linked runtime: every
    /// runtime import table entry (`baml_rt_*`), every BEP-092 native
    /// (`__baml_rust_*`), and the worker global `BAML_WASM_WORKER`. Kept
    /// exports are tree-shaking roots, so none of these is removed.
    pub fn for_runtime_compile() -> Self {
        let mut filter = Self::default();
        filter.names.push("BAML_WASM_WORKER".into());
        filter.prefixes.push("baml_rt_".into());
        filter.prefixes.push("__baml_rust_".into());
        filter
    }

    /// [`ExportFilter::default`] with only the named feature exports
    /// (`baml_feature_<name>`) instead of all of them. A named feature the
    /// runtime does not export is ignored, so that a program can be linked
    /// against a runtime built before the feature existed.
    pub fn with_features<'a>(features: impl IntoIterator<Item = &'a str>) -> Self {
        let mut filter = Self::default();
        filter.prefixes.retain(|p| p != FEATURE_PREFIX);
        // A prefix equal to the whole export name keeps that export, and is
        // not an error when the runtime lacks it (unlike `names`).
        filter
            .prefixes
            .extend(features.into_iter().map(|f| format!("{FEATURE_PREFIX}{f}")));
        filter
    }

    /// Whether an export with this name is kept.
    pub fn keeps(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name) || self.prefixes.iter().any(|p| name.starts_with(p))
    }
}

/// Which runtime table slots are roots of tree shaking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableRoots {
    /// Every function in any element segment is a root. Always sound.
    #[default]
    AllSlots,
    /// If the runtime module carries the `linking` and `reloc.*` sections
    /// that `wasm-ld --emit-relocs` writes, a runtime table slot is a root
    /// only if its table index is taken in static data or in code of a
    /// reachable function; other slots are left empty. Each relocation is
    /// checked against the table index it points at, so sections that a
    /// post-link tool left stale are reported as an error instead of being
    /// trusted. Without those sections this behaves like
    /// [`TableRoots::AllSlots`]. Program table slots are always roots.
    ///
    /// The relocations also describe the runtime's static data, symbol by
    /// symbol. A data symbol is then live only if live code, a live data
    /// symbol, a live global's initial value, or a word of the program's
    /// data refers to it, and the table indices and addresses stored in dead
    /// data create no roots. Dead data is zeroed and the runtime's data
    /// segments are split at runs of zeros. Bytes no data symbol covers are
    /// always kept. A module whose data the relocations do not fully
    /// describe (passive or non-constant segments, PIC or TLS relocations,
    /// `memory.init` or `data.drop` in code) keeps all data, as with
    /// [`TableRoots::RelocationsKeepData`].
    Relocations,
    /// Like [`TableRoots::Relocations`], but all static data is kept and
    /// every table index stored in data is a root. For size measurements.
    RelocationsKeepData,
}

/// Options for [`link`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkOptions {
    /// Which exports the result keeps.
    pub exports: ExportFilter,
    /// Remove unreachable functions, imports, globals, and types. When
    /// false, everything both inputs define is kept (useful to measure what
    /// shaking saves).
    pub tree_shake: bool,
    /// Which table slots are roots of tree shaking.
    pub table_roots: TableRoots,
    /// Keep the `name` section, rewritten to the new indices.
    pub keep_names: bool,
    /// Keep other custom sections (`producers`, `target_features`, and
    /// unknown ones) from both inputs. `linking`, `reloc.*`, and DWARF
    /// (`.debug_*`) sections are always dropped, because they describe the
    /// inputs' code layout, which linking changes.
    pub keep_custom_sections: bool,
}

impl Default for LinkOptions {
    fn default() -> Self {
        LinkOptions {
            exports: ExportFilter::default(),
            tree_shake: true,
            table_roots: TableRoots::AllSlots,
            keep_names: false,
            keep_custom_sections: false,
        }
    }
}

impl LinkOptions {
    /// Options for a program that calls `reflect.Package.compile`: the
    /// exports of [`ExportFilter::for_runtime_compile`], with shaking on.
    pub fn for_runtime_compile() -> Self {
        LinkOptions {
            exports: ExportFilter::for_runtime_compile(),
            ..LinkOptions::default()
        }
    }
}

/// Sizes and counts that describe a link.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkStats {
    /// Size of the runtime module in bytes.
    pub runtime_bytes: usize,
    /// Size of the program module in bytes.
    pub program_bytes: usize,
    /// Size of the output in bytes.
    pub output_bytes: usize,
    /// Size of the output's code section contents in bytes.
    pub output_code_bytes: usize,
    /// Functions defined by the two inputs together.
    pub functions_before: u32,
    /// Functions defined by the output.
    pub functions_after: u32,
    /// Defined functions removed by tree shaking.
    pub functions_removed: u32,
    /// Runtime function imports removed, as `module.name`.
    pub imports_removed: Vec<String>,
    /// Defined globals removed.
    pub globals_removed: u32,
    /// Runtime table slots left empty because nothing takes their index
    /// ([`TableRoots::Relocations`]).
    pub table_slots_cleared: u32,
    /// Whether relocation information was used for table roots.
    pub used_relocations: bool,
    /// Whether the runtime's static data was shaken by data symbol.
    pub used_data_symbols: bool,
    /// Bytes stored in the runtime's data segments before linking.
    pub runtime_data_bytes_before: usize,
    /// Bytes of runtime data stored in the output.
    pub runtime_data_bytes_after: usize,
    /// Runtime data symbols found unreachable (zeroed).
    pub data_symbols_removed: u32,
}

/// The linked module.
#[derive(Clone, Debug)]
pub struct LinkedModule {
    /// The module bytes.
    pub bytes: Vec<u8>,
    /// Initial memory size in 64 KiB pages.
    pub memory_pages: u64,
    /// Initial table size.
    pub table_size: u64,
    /// Sizes and counts.
    pub stats: LinkStats,
}

/// What is wrong with one program import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportProblem {
    /// The runtime exports nothing with this name.
    NotExported,
    /// The runtime exports this name as a different kind of entity.
    WrongKind {
        /// The kind the runtime exports.
        found: String,
    },
    /// The runtime's entity has a different type.
    TypeMismatch {
        /// The type the runtime exports.
        found: String,
    },
}

/// A program import that could not be resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedImport {
    /// The import's module name.
    pub module: String,
    /// The import's field name.
    pub name: String,
    /// The kind and type the program expects, as text.
    pub expected: String,
    /// What is wrong.
    pub problem: ImportProblem,
}

impl fmt::Display for UnresolvedImport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}.{}` {}: ", self.module, self.name, self.expected)?;
        match &self.problem {
            ImportProblem::NotExported => f.write_str("not exported by the runtime module"),
            ImportProblem::WrongKind { found } => {
                write!(f, "the runtime module exports a {found} with this name")
            }
            ImportProblem::TypeMismatch { found } => {
                write!(f, "the runtime module exports {found}")
            }
        }
    }
}

/// An error from [`link`] or [`RuntimeModuleInfo::parse`].
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// An input is not a valid module.
    #[error("invalid {which}: {message}")]
    InvalidInput {
        /// The input.
        which: Which,
        /// The validator's or parser's message.
        message: String,
    },
    /// An input uses something the linker does not handle.
    #[error("{which} uses {message}, which the linker does not support")]
    Unsupported {
        /// The input.
        which: Which,
        /// What it uses.
        message: String,
    },
    /// Program imports that do not resolve to runtime exports.
    #[error("{} program import(s) do not match the runtime module's exports:\n{}", .0.len(), format_list(.0))]
    Imports(Vec<UnresolvedImport>),
    /// The program's segments or sizes conflict with the runtime's layout.
    #[error("layout conflict: {0}")]
    Layout(String),
    /// Both inputs export a kept name.
    #[error("both modules export `{0}`")]
    DuplicateExport(String),
    /// A name in [`ExportFilter::names`] is exported by neither input.
    #[error("export `{0}` is in the keep list but neither module exports it")]
    MissingExport(String),
    /// Re-encoding failed; this indicates a linker bug.
    #[error("internal linker error: {0}")]
    Internal(String),
    /// The output failed validation; this indicates a linker bug.
    #[error("linked module failed validation: {0}")]
    Validation(String),
}

fn format_list(v: &[UnresolvedImport]) -> String {
    v.iter()
        .map(|u| format!("  - {u}"))
        .collect::<Vec<_>>()
        .join("\n")
}

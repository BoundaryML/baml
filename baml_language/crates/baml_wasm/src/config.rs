//! Inputs that depend on the target runtime or link mode: worker layout,
//! import names, and (for dynamic modules) reserved bases.

/// Absolute addresses and indices reserved for one dynamic program module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleBases {
    /// First byte of linear memory reserved for this module's static data.
    pub data_base: u32,
    /// First table slot reserved for this module's functions (at least 1).
    pub table_base: u32,
    /// First site id reserved for this module (at least 1).
    pub site_base: u32,
}

impl Default for ModuleBases {
    fn default() -> Self {
        Self {
            data_base: 0,
            table_base: 1,
            site_base: 1,
        }
    }
}

/// A `(module, name)` import name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImportName {
    pub module: String,
    pub name: String,
}

impl ImportName {
    pub fn new(module: &str, name: &str) -> Self {
        Self {
            module: module.to_string(),
            name: name.to_string(),
        }
    }
}

/// How compiled code obtains the `OSWorker` address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerAddr {
    /// Relocatable `.o` mode: an undefined data symbol resolved by `wasm-ld`
    /// (`R_WASM_MEMORY_ADDR_SLEB` on `BAML_WASM_WORKER`).
    DataSymbol(String),
    /// Dynamic `.wasm` mode: an imported immutable `i32` global (`env.BAML_WASM_WORKER`).
    ImportedGlobal(ImportName),
    /// Test / fixed-address mode: a constant address.
    Constant(u32),
}

/// Byte offsets of the worker fields that compiled code touches.
///
/// The status word is read with one `i32.load16_u`: byte 0 is nonzero when an
/// exception is pending, byte 1 is nonzero when the task is suspending.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerLayout {
    pub stack_limit: u32,
    pub stack_floor: u32,
    pub top_fp: u32,
    pub status: u32,
    pub resume_value: u32,
}

/// Mask of the status word's exception byte.
pub const STATUS_EXCEPTION_MASK: i32 = 0x00FF;
/// Mask of the status word's suspending byte.
pub const STATUS_SUSPEND_MASK: i32 = 0xFF00;

/// Everything the emitter needs to know about the runtime it targets.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct RuntimeConfig {
    pub memory_import: ImportName,
    pub table_import: ImportName,
    pub worker: WorkerAddr,
    pub layout: WorkerLayout,
    pub frame_for_every_call: bool,
    pub engine_stack_charge: bool,
    pub emit_names: bool,
}

impl RuntimeConfig {
    /// Default configuration for dynamic modules (`env.memory`,
    /// `env.__indirect_function_table`, `env.BAML_WASM_WORKER` global).
    pub fn new(layout: WorkerLayout) -> Self {
        Self {
            memory_import: ImportName::new("env", "memory"),
            table_import: ImportName::new("env", "__indirect_function_table"),
            worker: WorkerAddr::ImportedGlobal(ImportName::new("env", "BAML_WASM_WORKER")),
            layout,
            frame_for_every_call: true,
            engine_stack_charge: true,
            emit_names: true,
        }
    }

    /// Default configuration for Option A relocatable `.o` output linked by `wasm-ld`.
    pub fn for_object(layout: WorkerLayout) -> Self {
        Self {
            memory_import: ImportName::new("env", "memory"),
            table_import: ImportName::new("env", "__indirect_function_table"),
            worker: WorkerAddr::DataSymbol("BAML_WASM_WORKER".to_string()),
            layout,
            frame_for_every_call: true,
            engine_stack_charge: true,
            emit_names: true,
        }
    }
}

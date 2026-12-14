//! Inputs that depend on the runtime: worker layout, import names, and the
//! address and index ranges reserved for a program module.

/// Absolute addresses and indices reserved for one program module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleBases {
    /// First byte of linear memory reserved for this module's static data.
    pub data_base: u32,
    /// First table slot reserved for this module's functions. Must be at
    /// least 1, because table index 0 is never a valid function.
    pub table_base: u32,
    /// First site id reserved for this module. Must be at least 1, because
    /// site id 0 is never assigned.
    pub site_base: u32,
}

/// A `(module, name)` import name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportName {
    /// The import's module name.
    pub module: String,
    /// The import's field name.
    pub name: String,
}

impl ImportName {
    /// Builds an import name.
    pub fn new(module: &str, name: &str) -> Self {
        ImportName {
            module: module.to_string(),
            name: name.to_string(),
        }
    }
}

/// How compiled code obtains the worker address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerAddr {
    /// An imported immutable `i32` global.
    ImportedGlobal(ImportName),
    /// A constant address.
    Constant(u32),
}

/// Byte offsets of the worker fields that compiled code touches.
///
/// The status word is read with one `i32.load16_u`: byte 0 is nonzero when an
/// exception is pending, byte 1 is nonzero when the task is suspending.
/// Pointer fields (`stack_limit`, `top_fp`) are read and written as `i32` in
/// the low four bytes of their 8-byte slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerLayout {
    /// `worker.stack_limit`: the lowest address a frame may start at.
    pub stack_limit: u32,
    /// `worker.top_fp`: the frame pointer of the innermost compiled frame,
    /// stored before runtime and indirect calls.
    pub top_fp: u32,
    /// The 16-bit status word (exception byte, suspending byte).
    pub status: u32,
    /// `worker.resume_value`: the 16-byte boxed value delivered on resume.
    pub resume_value: u32,
}

/// Mask of the status word's exception byte.
pub const STATUS_EXCEPTION_MASK: i32 = 0x00FF;
/// Mask of the status word's suspending byte.
pub const STATUS_SUSPEND_MASK: i32 = 0xFF00;

/// Everything the emitter needs to know about the runtime it targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// The imported linear memory.
    pub memory_import: ImportName,
    /// The imported function table (`funcref`).
    pub table_import: ImportName,
    /// How the worker address is obtained.
    pub worker: WorkerAddr,
    /// Worker field offsets.
    pub layout: WorkerLayout,
    /// Give every BAML function that makes a collecting or suspendable
    /// non-tail call a frame (at least the 16-byte header), so that
    /// recursion depth is bounded by the task stack. When false, a function
    /// with nothing to spill passes `fp` through and has no frame.
    pub frame_for_every_call: bool,
    /// Add the engine stack charge (`plan::engine_frame_charge`) to every
    /// frame, so that the task stack also bounds the wasm engine's own call
    /// stack. When false, a frame is only its header, scratch, and spill
    /// slots.
    pub engine_stack_charge: bool,
    /// Emit a `name` section with function names.
    pub emit_names: bool,
}

impl RuntimeConfig {
    /// A configuration with the default import names (`env.memory`,
    /// `env.__indirect_function_table`, `env.BAML_WASM_WORKER`), the given
    /// worker layout, frames for every call, the engine stack charge, and a name
    /// section.
    pub fn new(layout: WorkerLayout) -> Self {
        RuntimeConfig {
            memory_import: ImportName::new("env", "memory"),
            table_import: ImportName::new("env", "__indirect_function_table"),
            worker: WorkerAddr::ImportedGlobal(ImportName::new("env", "BAML_WASM_WORKER")),
            layout,
            frame_for_every_call: true,
            engine_stack_charge: true,
            emit_names: true,
        }
    }
}

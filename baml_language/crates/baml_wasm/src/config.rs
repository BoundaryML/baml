#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleBases {
    pub data_base: u32,
    pub table_base: u32,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerAddr {
    DataSymbol(String),
    ImportedGlobal(ImportName),
    Constant(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerLayout {
    pub stack_limit: u32,
    pub top_fp: u32,
    pub status: u32,
    pub resume_value: u32,
}

pub const STATUS_EXCEPTION_MASK: i32 = 0x00FF;
pub const STATUS_SUSPEND_MASK: i32 = 0xFF00;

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

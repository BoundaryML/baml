#[cfg(target_family = "wasm")]
mod exports;

pub mod status {
    pub const OK: i32 = 0;
    pub const PENDING: i32 = 0;
    pub const DONE: i32 = 1;
    pub const YIELDED: i32 = 1;
    pub const NOT_FOUND: i32 = -1;
    pub const INVALID: i32 = -6;
    pub const BUSY: i32 = -7;
    pub const NO_MEMORY: i32 = -9;
}

pub const REQUIRED_EXPORTS: &[&str] = &[
    "baml_wasm_init",
    "baml_wasm_program_descriptor",
    "baml_wasm_register_program",
    "baml_wasm_program_info",
    "baml_wasm_call",
    "baml_wasm_poll",
    "baml_wasm_discard",
    "baml_wasm_tick",
    "baml_wasm_last_error",
    "baml_wasm_panic_message",
    "baml_wasm_alloc",
    "baml_wasm_free",
    "baml_wasm_complete",
];

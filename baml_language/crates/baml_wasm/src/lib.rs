//! WebAssembly backend: typed CFG IR, GC-root verifier, liveness-based local
//! allocator, optimized spill planner, Beyond Relooper structurer, dual
//! relocatable `.o` / dynamic `.wasm` encoder, and MIR lowering.

pub mod alloc;
pub mod config;
pub mod error;
pub mod gc_verify;
pub mod ir;
pub mod lower;
pub mod module;
pub mod obj;
pub mod plan;
pub mod site_table;
pub mod structure;
mod util;

pub use baml_native_plan::reach::format_func_display_name;
pub use config::{ImportName, ModuleBases, RuntimeConfig, WorkerAddr, WorkerLayout};
pub use error::EmitError;
pub use ir::{
    BlockId, Callee, DataSegId, Effects, FuncId, Function, FunctionAbi, Inst, LocalClass, LocalId,
    Operand, OverflowAction, ParamKind, ResultBox, ResumeDelivery, SafepointCall, Terminator,
    TypeId, ValueLocal,
};
pub use lower::{
    CompileError, CompileOptions, DynamicSpec, ImportedFunction, PackMode, PackTargetSpec,
    RuntimeProfile, UnsupportedMir, WasmObject, compile, compile_dynamic, compile_dynamic_scion,
    compile_object, compile_object_with_image, compile_with_image, reachable_user_rust_crates,
    reaches_runtime_compile, runtime_import_signature, worker_layout,
};
pub use module::{
    DataReloc, DynamicModuleOutput, ExportedDataSym, ModuleBuilder, ObjectOutput, ScionWasmOutput,
    validate_module, validate_module_exports,
};
pub use site_table::{
    RefKind, RefSlot, SITE_TABLE_VERSION, SiteEntry, SiteTableError, decode_site_table,
    encode_site_table, encode_site_table_words,
};

/// Returns every `baml_rt_*` runtime helper symbol that dynamically compiled
/// wasm modules (`reflect.Package.compile`) may import from the host instance.
pub fn dynamic_host_runtime_exports() -> impl Iterator<Item = &'static str> {
    baml_native_plan::runtime_imports::RUNTIME_IMPORTS
        .iter()
        .filter(|imp| imp.availability != baml_native_plan::runtime_imports::Availability::PackMain)
        .map(|imp| imp.symbol)
}

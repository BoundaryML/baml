//! The backend-independent core of the WebAssembly code generator.
//!
//! This crate turns a function-level IR into a wasm *program module* as
//! described in `WASM_BACKEND.md`: compiled functions keep their GC roots and
//! suspended state in frames on a task stack in linear memory, every
//! safepoint call is followed by a status check, and suspended tasks are
//! resumed frame by frame through per-function resume thunks. The crate does
//! not know about MIR or the real runtime; the runtime layout comes in through
//! [`RuntimeConfig`].
//!
//! Pipeline, per function:
//!
//! 1. The lowering builds a [`Function`]: blocks of straight-line [`Inst`]s
//!    over typed locals, each ending in a [`Terminator`]. Calls that are
//!    safepoints are [`Terminator::Safepoint`] terminators.
//! 2. Planning ([`plan`]) computes liveness, spills, the frame layout, and
//!    site ids, and expands safepoints, the prologue, and resume entry.
//! 3. Structuring ([`structure`]) makes the CFG reducible and emits nested
//!    `block`/`loop`/`br` code.
//! 4. [`ModuleBuilder::finish`] encodes the module with its site table
//!    ([`site_table`]).
//!
//! # Example
//!
//! A function that allocates through a runtime import, keeps a reference
//! live across the call, and returns.
//!
//! ```
//! use baml_wasm::*;
//! use wasm_encoder::{Instruction, ValType};
//!
//! let config = RuntimeConfig::new(WorkerLayout {
//!     stack_limit: 0, top_fp: 8, status: 16, resume_value: 32,
//! });
//! let bases = ModuleBases { data_base: 4096, table_base: 1, site_base: 1 };
//! let mut mb = ModuleBuilder::new(config, bases);
//!
//! // Runtime imports: an allocator and a stack-overflow raiser.
//! let alloc = mb.import_function("rt", "alloc", &[ValType::I64], &[ValType::I32]);
//! let overflow = mb.import_function("rt", "stack_overflow", &[], &[]);
//!
//! // fn pair(r: ref) -> ref { let s = alloc(1); return r }
//! let pair = mb.declare_function("pair", &[ParamKind::RawRef], &[ValType::I32]);
//! let mut f = mb.new_function(pair);
//! f.set_overflow(OverflowAction::CallAndReturn(overflow));
//! let r = f.param(0)[0];
//! let s = f.new_local(ValType::I32, LocalClass::RawRef);
//! let (entry, done, unwind) = (f.entry(), f.new_block(), f.new_block());
//! f.terminate(entry, Terminator::Safepoint(Box::new(SafepointCall {
//!     callee: Callee::Direct(alloc),
//!     args: vec![Operand::I64(1)],
//!     results: vec![s],
//!     effects: Effects { may_collect: true, may_throw: true, may_suspend: false },
//!     resume: ResumeDelivery::None,
//!     next: done,
//!     on_exception: Some(unwind),
//! })));
//! f.terminate(done, Terminator::Return(vec![Operand::Local(r)]));
//! f.terminate(unwind, Terminator::Return(vec![Operand::I32(0)]));
//! mb.define_function(pair, f).unwrap();
//! mb.export_function(pair, "pair");
//!
//! let out = mb.finish().unwrap();
//! validate_module(&out.bytes).unwrap();
//! // `r` is spilled to the 8-byte slot in the frame header.
//! let sites = site_table::decode_site_table(&out_site_table(&out)).unwrap();
//! assert_eq!(sites[0].refs, vec![site_table::RefSlot { offset: 8, kind: site_table::RefKind::RawPtr }]);
//! # fn out_site_table(out: &EncodedModule) -> Vec<u8> {
//! #     // The site table is the last thing in the data segment.
//! #     let data = data_segment(&out.bytes);
//! #     let start = (out.site_table_addr - 4096) as usize;
//! #     data[start..start + out.site_table_len as usize].to_vec()
//! # }
//! # fn data_segment(bytes: &[u8]) -> Vec<u8> {
//! #     for p in wasmparser::Parser::new(0).parse_all(bytes) {
//! #         if let Ok(wasmparser::Payload::DataSection(r)) = p {
//! #             for d in r { return d.unwrap().data.to_vec(); }
//! #         }
//! #     }
//! #     unreachable!()
//! # }
//! ```
//!
//! # Contract for the lowering
//!
//! - Every block starts and ends with an empty operand stack. Branch
//!   conditions and switch indices are `i32` locals.
//! - Locals have a [`LocalClass`]. References (`Value` halves and `RawRef`)
//!   are spilled at every site where they are live and reloaded after it;
//!   scalars only at suspendable sites. A `Derived` local live across a site
//!   is an error ([`EmitError::DerivedLiveAcrossSite`]).
//! - A BAML callee's `fp` argument is [`Operand::FrameAddr`]`(0)`; in a tail
//!   call it is [`Operand::IncomingFp`].
//! - A suspendable call's results must be exactly the locals named by its
//!   [`ResumeDelivery`].
//! - Frame scratch space comes from [`Function::reserve_scratch`]; it is not
//!   scanned by the collector.

pub mod config;
pub mod error;
pub mod ir;
pub mod link;
pub mod lower;
pub mod module;
pub mod plan;
pub mod site_table;
pub mod structure;
mod util;

pub use baml_native_plan::CompileRoots;
pub use config::{
    ImportName, ModuleBases, RuntimeConfig, STATUS_EXCEPTION_MASK, STATUS_SUSPEND_MASK, WorkerAddr,
    WorkerLayout,
};
pub use error::EmitError;
pub use ir::{
    BlockId, Callee, Effects, FuncId, Function, FunctionAbi, Inst, LocalClass, LocalId, Operand,
    OverflowAction, ParamKind, ResultBox, ResumeDelivery, SafepointCall, Terminator, TypeId,
    ValueLocal,
};
pub use lower::{
    CompileError, CompileOptions, DynamicSpec, ImportedFunction, PackMode, PackTargetSpec,
    RuntimeProfile, UnsupportedMir, WasmObject, compile, compile_dynamic, compile_with_image,
    reaches_runtime_compile, runtime_import_signature, worker_layout,
};
pub use module::{EncodedModule, FinishValue, FunctionInfo, ModuleBuilder, validate_module};

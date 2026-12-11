//! Backend-independent planning for ahead-of-time BAML backends.
//!
//! `baml_cranelift` (native code) and the WebAssembly emitter both compile a
//! [`LinkedMirProgram`]. This crate holds the analysis they share: everything
//! that depends only on MIR and on the runtime's data model, not on the
//! instruction set or the object format. It has no dependency on Cranelift and
//! builds for `wasm32-unknown-unknown`.
//!
//! # What a backend calls, in order
//!
//! 1. **Roots.** Build [`CompileRoots`], usually with
//!    [`CompileRoots::root_package`]. The roots are the exported functions,
//!    types, and globals; their order fixes the export-table order.
//! 2. **Reachability.** [`reach::analyze`] returns the [`reach::ReachableSet`]:
//!    the closed world for one compile. It lists every function body to
//!    compile ([`reach::CompiledFuncSpec`], including flattened nested
//!    lambdas) with its symbol name, call ABI per parameter and return
//!    ([`reach::CallValAbi`]), type arity, and interprocedural `can_throw`;
//!    the functions that need a uniform-signature trampoline
//!    (`trampoline_funcs`); class hooks; BEP-092 `rust function` imports with
//!    their resolved ABI ([`reach::Bep092CallAbi`]); and every static string,
//!    byte blob, and type object ([`reach::TypeKey`]) the program uses, each
//!    with a dense index.
//! 3. **Declare function handles.** The backend gives each compiled function,
//!    each trampoline ([`symbol_names::trampoline_symbol`]), each class hook
//!    adapter ([`symbol_names::class_hook_symbol`],
//!    [`static_meta::ClassHookFuncs`]), and each BEP-092 import a handle of its
//!    own type.
//! 4. **Static metadata.** [`static_meta::prepare_static_metadata`] takes those
//!    handles and returns the [`static_meta::StaticMetadataPlan`]: the
//!    Borsh-encoded metadata blob that `baml_rt_init_static_metadata` decodes
//!    at startup, the ordered list of function handles the blob refers to, and
//!    the slot index of every class, enum, variant, interface, type, function
//!    object, and long string in the runtime's pointer tables. Lowering uses
//!    these indices to load static objects.
//! 5. **Runtime imports.** [`runtime_imports::RUNTIME_IMPORTS`] lists every
//!    `baml_rt_*` function compiled code calls, with its signature in a
//!    backend-neutral vocabulary and its effects (may collect, may throw, may
//!    suspend, calls BAML). Declare the imports from it and use the effects to
//!    decide spills, exception checks, and suspension points.
//! 6. **Per function.** While lowering one [`reach::CompiledFuncSpec`]:
//!    [`safepoint::analyze_safepoint_points`] gives the prologue-check decision
//!    and the loop back edges that need a preemption poll;
//!    [`patterns::match_plain_spawn`] finds `spawn { body }` blocks that can
//!    skip the `Plan` allocation; [`patterns::is_tail_position_call`] checks
//!    the backend-independent tail-call conditions; and the type-template
//!    helpers in [`reach`] (`template_to_type_key`, `runtime_ty_to_template`,
//!    `dest_list_elem_template`, `instance_value_header` in [`static_meta`],
//!    and others) map MIR types to static type objects and header words.
//!
//! All results are deterministic: the same program and roots produce the same
//! sets, indices, and bytes.

pub mod patterns;
pub mod reach;
pub mod reloc;
pub mod runtime_imports;
pub mod safepoint;
pub mod static_meta;
pub mod symbol_names;

use baml_bcu::{FuncId, FuncKey, GlobalId, TypeDefId, mir::MirFunctionKind};
use baml_mir_linker::LinkedMirProgram;

/// Explicit compilation roots exported from the compiled program.
#[derive(Debug, Clone, Default)]
pub struct CompileRoots {
    /// Exported BAML functions (order determines `ExportTable::funcs_ptr` indices).
    pub funcs: Vec<FuncId>,
    /// Exported nominal type definitions (`Class`, `Enum`, `Interface`).
    pub types: Vec<TypeDefId>,
    /// Exported top-level program globals.
    pub globals: Vec<GlobalId>,
}

impl CompileRoots {
    /// Collects every user-callable free function, nominal type, and global
    /// declared in `program.root_package`, in deterministic table order.
    pub fn root_package(program: &LinkedMirProgram) -> Self {
        let pkg = program.package(program.root_package);

        let funcs = pkg
            .func_range
            .clone()
            .map(FuncId::new)
            .filter(|&fid| {
                let (_, lf) = program.func(fid);
                matches!(lf.key, FuncKey::Free(_))
                    && lf.body.origin.is_user_callable()
                    && matches!(lf.body.kind, MirFunctionKind::Bytecode(_))
            })
            .collect();

        let types = pkg.type_def_range.clone().map(TypeDefId::new).collect();
        let globals = pkg.global_range.clone().map(GlobalId::new).collect();

        Self {
            funcs,
            types,
            globals,
        }
    }
}

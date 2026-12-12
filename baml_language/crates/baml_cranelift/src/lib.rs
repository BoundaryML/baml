//! Clean-room, Salsa-free Cranelift AOT backend compiling
//! [`baml_mir_linker::LinkedMirProgram`] to relocatable native `.o` object
//! bytes in memory (Model B1 parallel Cranelift compilation).
//!
//! This crate is compile-only: it never spawns external linkers, never touches
//! the filesystem, and depends strictly on `baml_base`, `baml_type`, `baml_bcu`,
//! `baml_mir_linker`, `bex2_heap_types`, and `bex2_abi`.

mod codegen;
#[cfg(any(debug_assertions, test))]
mod gc_verify;
mod heap_ops;
mod lower;
mod reach;
mod rodata;
mod symbols;
mod trampoline;

use baml_bcu::{
    FuncId, FuncKey, GlobalId, TypeDefId,
    mir::{MirFunctionKind, OptLevel},
};
use baml_mir_linker::LinkedMirProgram;

/// Explicit compilation roots exported from the resulting native object.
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

/// CLI entrypoint dispatch configuration embedded into `baml_pack_dispatch`.
#[derive(Debug, Clone)]
pub enum PackMode {
    /// Single-entrypoint packed executable targeting `ExportTable::funcs[func_index]`.
    Single {
        func_index: u32,
        display_name: String,
    },
    /// Multi-subcommand packed executable dispatching on `argv[1]`.
    Subcommands(Vec<PackTargetSpec>),
}

/// One subcommand target in [`PackMode::Subcommands`].
#[derive(Debug, Clone)]
pub struct PackTargetSpec {
    pub func_index: u32,
    pub display_name: String,
    pub subcommand_name: String,
}

/// Target triple string (e.g. `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TargetTriple(pub String);

impl TargetTriple {
    /// Returns the host machine's target triple.
    pub fn host() -> Self {
        Self(target_lexicon::Triple::host().to_string())
    }
}

/// Controls inline allocation fast paths vs checked slow-path allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeProfile {
    /// Inline bump allocation fast path for non-finalizable class instances.
    #[default]
    Release,
    /// Routes all allocations through runtime slow paths so `BAML_GC_STRESS=1`
    /// triggers collection on every single allocation.
    Checked,
}

/// Codegen options for [`compile`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CompileOptions {
    pub opt_level: OptLevel,
    pub profile: RuntimeProfile,
    pub emit_clif: bool,
    pub emit_disassembly: bool,
}

/// In-memory relocatable native object file produced by [`compile`].
#[derive(Debug, Clone)]
pub struct NativeObject {
    /// Raw ELF / Mach-O / COFF `.o` bytes.
    pub object: Vec<u8>,
    /// Exact Borsh-serialized [`bex2_abi::StaticProgramMetadata`] bytes embedded
    /// into `__baml_static_meta_bytes` inside [`Self::object`].
    pub static_meta_bytes: Vec<u8>,
    /// Target triple the object was compiled for.
    pub target: TargetTriple,
    /// Total number of compiled functions emitted (BAML functions + lambdas + stubs).
    pub functions: usize,
    /// `true` iff any reachable `rust "<crate>"` function requires an async I/O
    /// stdlib crate (`std_fs`, `std_net`, `std_process`, `std_http`, or `std_ws`).
    pub needs_io_runtime: bool,
    /// Sorted set of BEP-092 `rust "<crate>"` crate names referenced by reachable
    /// `rust function`s (`"default"` when unspecified).
    pub needed_rust_crates: std::collections::BTreeSet<String>,
    /// Optional concatenated CLIF IR dump when [`CompileOptions::emit_clif`] is set.
    pub clif: Option<String>,
    /// Optional concatenated disassembly when [`CompileOptions::emit_disassembly`] is set.
    pub disassembly: Option<String>,
}

/// Diagnostic payload for an unsupported MIR construct encountered during lowering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedMir {
    pub function: String,
    pub construct: String,
    pub detail: String,
}

impl std::fmt::Display for UnsupportedMir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unsupported MIR in `{}` ({}): {}",
            self.function, self.construct, self.detail
        )
    }
}

/// Errors returned by [`compile`].
#[derive(Debug, thiserror::Error)]
pub enum CompileError {
    #[error("invalid target triple `{triple}`: {detail}")]
    InvalidTarget { triple: String, detail: String },

    #[error("{0}")]
    UnsupportedMir(UnsupportedMir),

    #[error("Cranelift codegen failed: {0}")]
    Codegen(String),

    #[error("object module emission failed: {0}")]
    Module(String),

    #[error("relocatable object serialization failed: {0}")]
    Object(String),
}

impl From<cranelift_module::ModuleError> for CompileError {
    fn from(err: cranelift_module::ModuleError) -> Self {
        Self::Module(err.to_string())
    }
}

/// Pure AOT codegen: compiles a [`LinkedMirProgram`] into in-memory relocatable
/// `.o` object bytes using Model B1 parallel Cranelift compilation.
pub fn compile(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    target: &TargetTriple,
    options: &CompileOptions,
) -> Result<NativeObject, CompileError> {
    codegen::compile_program(program, roots, pack, target, *options)
}

#[cfg(test)]
mod tests {
    use baml_base::{ClaimedIdentity, Name};
    use baml_bcu::{
        BcuMeta, FuncId, FuncKey, GlobalId, LocalClassDecl, LocalClassField, LocalFunc,
        LocalGlobal, LocalTypeDecl, LocalTypeDef, PackageInterface, TypeDefId,
        mir::{
            AggregateKind, BasicBlock, BinOp, BlockId, BoundFrame, CellId, Constant, Local,
            LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place,
            RuntimeTy, Rvalue, Statement, StatementKind, Terminator, TyTemplate,
        },
    };
    use baml_mir_linker::{LinkedMirProgram, LinkedPackage, PackageIdx, PackageKind};
    use baml_type::{CallLayout, ClassCrossing, WireName, wire::Digest};

    use super::*;

    fn minimal_int_program(return_value: i64) -> LinkedMirProgram {
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(return_value))),
            },
            span: None,
        });
        bb0.terminator = Some(Terminator::Return);

        let body = MirFunctionBody {
            blocks: vec![bb0],
            entry: BlockId(0),
            locals: vec![LocalDecl {
                name: None,
                ty: RuntimeTy::Int,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
            captures: Vec::new(),
        };

        let func = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("answer"))),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(body),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let pkg = LinkedPackage {
            idx: PackageIdx::new(0),
            display_name: Name::new("test_pkg"),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            meta_digest: Digest::default(),
            module_digest: Digest::default(),
            meta: BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: Vec::new(),
                rows: PackageInterface::default(),
            },
            file_range: 0..0,
            type_def_range: 0..0,
            global_range: 0..0,
            func_range: 0..1,
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
        };

        LinkedMirProgram {
            packages: vec![pkg],
            init_order: Vec::new(),
            root_package: PackageIdx::new(0),
            files: Vec::new(),
            type_defs: Vec::new(),
            globals: Vec::new(),
            funcs: vec![(PackageIdx::new(0), func)],
            impl_rules: Vec::new(),
            well_known_types: Vec::new(),
        }
    }

    #[test]
    fn compiles_minimal_program_deterministically() {
        let program = minimal_int_program(42);
        let roots = CompileRoots::root_package(&program);
        assert_eq!(roots.funcs, vec![FuncId::new(0)]);

        let pack = PackMode::Single {
            func_index: 0,
            display_name: "answer".to_string(),
        };
        let target = TargetTriple::host();
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: true,
        };

        let obj1 = compile(&program, &roots, Some(&pack), &target, &opts).expect("compile 1");
        let obj2 = compile(&program, &roots, Some(&pack), &target, &opts).expect("compile 2");

        assert!(!obj1.object.is_empty());
        assert_eq!(
            obj1.object, obj2.object,
            "parallel compile must be byte-deterministic"
        );
        assert!(obj1.functions > 0);
        assert!(obj1.clif.as_deref().is_some_and(|s| !s.is_empty()));
        assert!(obj1.disassembly.as_deref().is_some_and(|s| !s.is_empty()));
    }

    #[test]
    fn rejects_invalid_target_triple() {
        let program = minimal_int_program(7);
        let roots = CompileRoots::root_package(&program);
        for bad in [
            "not-a-valid-triple-at-all",
            "i686-unknown-linux-gnu",
            "s390x-unknown-linux-gnu",
        ] {
            let err = compile(
                &program,
                &roots,
                None,
                &TargetTriple(bad.to_string()),
                &CompileOptions::default(),
            )
            .expect_err("invalid or unsupported triple should error");
            assert!(
                matches!(err, CompileError::InvalidTarget { .. }),
                "expected InvalidTarget for {bad}, got {err:?}"
            );
        }

        // Also verify out-of-bounds PackMode::func_index is rejected cleanly.
        let bad_pack = PackMode::Single {
            func_index: 99,
            display_name: "oob".to_string(),
        };
        let err = compile(
            &program,
            &roots,
            Some(&bad_pack),
            &TargetTriple::host(),
            &CompileOptions::default(),
        )
        .expect_err("out-of-bounds pack func_index should error");
        assert!(matches!(err, CompileError::Module(_)));
    }

    /// Builds a MIR program exercising ALL shared mutable `Value` slot kinds:
    /// - class instance field read & write (`Place::Field`)
    /// - captured cell deref read & write (`Place::Deref`)
    /// - tuple slot read & write (`Place::Field`)
    /// - global slot read & write (`StatementKind::StoreGlobal`, `Constant::GlobalItem`)
    fn atomic_slots_program() -> LinkedMirProgram {
        let class_id = TypeDefId::new(0);
        let global_id = GlobalId::new(0);

        let local_decl = |ty: RuntimeTy, is_captured: bool| LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured,
            maybe_omitted: false,
            checked_unknown: false,
        };

        // Locals:
        // _0: int (return value)
        // _1: Boxed (instance)
        // _2: int (captured cell)
        // _3: (int, int) (tuple)
        // _4: int (tuple index = 1)
        // _5.._8: int temporaries for reads & sums
        let locals = vec![
            local_decl(RuntimeTy::Int, false),
            local_decl(RuntimeTy::Class(class_id, Box::new([])), false),
            local_decl(RuntimeTy::Int, true),
            local_decl(
                RuntimeTy::Tuple(Box::new([RuntimeTy::Int, RuntimeTy::Int])),
                false,
            ),
            local_decl(RuntimeTy::Int, false),
            local_decl(RuntimeTy::Int, false),
            local_decl(RuntimeTy::Int, false),
            local_decl(RuntimeTy::Int, false),
            local_decl(RuntimeTy::Int, false),
        ];

        let mut bb0 = BasicBlock::new(BlockId(0));
        let stmts = vec![
            // 1. Allocate class instance (plain init writes), then atomic write & read field 0.
            StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Aggregate {
                    kind: AggregateKind::Class {
                        class: class_id,
                        type_arg_templates: Vec::new(),
                        finalizable: false,
                    },
                    fields: vec![Operand::Constant(Constant::Int(10))],
                },
            },
            StatementKind::Assign {
                destination: Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                },
                value: Rvalue::Use(Operand::Constant(Constant::Int(11))),
            },
            StatementKind::Assign {
                destination: Place::Local(Local(5)),
                value: Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })),
            },
            // 2. Allocate cell, then atomic write & read via Place::Deref.
            StatementKind::FreshCell {
                local: Local(2),
                carry_value: false,
            },
            StatementKind::Assign {
                destination: Place::Deref(CellId::Local(Local(2))),
                value: Rvalue::Use(Operand::Constant(Constant::Int(22))),
            },
            StatementKind::Assign {
                destination: Place::Local(Local(6)),
                value: Rvalue::Use(Operand::Copy(Place::Deref(CellId::Local(Local(2))))),
            },
            // 3. Allocate tuple (stack buffer uses plain stores), then atomic slot write & read.
            StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::Aggregate {
                    kind: AggregateKind::Tuple {
                        element_templates: Vec::new(),
                    },
                    fields: vec![
                        Operand::Constant(Constant::Int(1)),
                        Operand::Constant(Constant::Int(2)),
                    ],
                },
            },
            StatementKind::Assign {
                destination: Place::Field {
                    base: Box::new(Place::Local(Local(3))),
                    field: 1,
                },
                value: Rvalue::Use(Operand::Constant(Constant::Int(33))),
            },
            StatementKind::Assign {
                destination: Place::Local(Local(7)),
                value: Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(Local(3))),
                    field: 1,
                })),
            },
            // 4. Atomic global store & load.
            StatementKind::StoreGlobal {
                global: global_id,
                value: Operand::Constant(Constant::Int(44)),
            },
            StatementKind::Assign {
                destination: Place::Local(Local(8)),
                value: Rvalue::Use(Operand::Constant(Constant::GlobalItem(global_id))),
            },
            // Sum all four reads into return local _0 so none are DCE'd.
            StatementKind::Assign {
                destination: Place::Local(Local(5)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(5))),
                    right: Operand::Copy(Place::Local(Local(6))),
                },
            },
            StatementKind::Assign {
                destination: Place::Local(Local(7)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(7))),
                    right: Operand::Copy(Place::Local(Local(8))),
                },
            },
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(5))),
                    right: Operand::Copy(Place::Local(Local(7))),
                },
            },
        ];
        bb0.statements = stmts
            .into_iter()
            .map(|kind| Statement { kind, span: None })
            .collect();
        bb0.terminator = Some(Terminator::Return);

        let body = MirFunctionBody {
            blocks: vec![bb0],
            entry: BlockId(0),
            locals,
            captures: Vec::new(),
        };

        let func = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("exercise_atomics"))),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(body),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let class_def = LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("Boxed"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: vec![LocalClassField {
                    name: Name::new("val"),
                    ty: RuntimeTy::Int,
                    template: TyTemplate::Int,
                    description: None,
                    alias: None,
                    docstring: None,
                    skip: false,
                    stream_done: false,
                    must_exist: true,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                }],
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 0,
                methods: Vec::new(),
                cleanup: None,
            }),
        };

        let global_def = LocalGlobal {
            namespace: Vec::new(),
            name: Name::new("G_COUNTER"),
            ty: RuntimeTy::Int,
            span: None,
        };

        let pkg = LinkedPackage {
            idx: PackageIdx::new(0),
            display_name: Name::new("atomic_test_pkg"),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            meta_digest: Digest::default(),
            module_digest: Digest::default(),
            meta: BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: Vec::new(),
                rows: PackageInterface::default(),
            },
            file_range: 0..0,
            type_def_range: 0..1,
            global_range: 0..1,
            func_range: 0..1,
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
        };

        LinkedMirProgram {
            packages: vec![pkg],
            init_order: Vec::new(),
            root_package: PackageIdx::new(0),
            files: Vec::new(),
            type_defs: vec![(PackageIdx::new(0), class_def)],
            globals: vec![(PackageIdx::new(0), global_def)],
            funcs: vec![(PackageIdx::new(0), func)],
            impl_rules: Vec::new(),
            well_known_types: Vec::new(),
        }
    }

    #[test]
    fn compiles_i128_atomics_across_all_three_targets_and_verifies_clif() {
        let program = atomic_slots_program();
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: true,
        };

        for triple in [
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "x86_64-pc-windows-msvc",
        ] {
            let native = compile(
                &program,
                &roots,
                None,
                &TargetTriple(triple.to_string()),
                &opts,
            )
            .unwrap_or_else(|e| panic!("failed to compile i128 atomics for {triple}: {e}"));
            assert!(
                !native.object.is_empty(),
                "empty object emitted for {triple}"
            );

            // Inspect emitted CLIF: shared heap fields, cells, tuple slots, and globals
            // MUST use `atomic_load.i128` / `atomic_store` (128-bit), while stack slots MUST
            // stay plain non-atomic loads/stores.
            // Note: Cranelift's CLIF formatter prints `atomic_store.i128` when the value
            // operand comes from another block and elides `.i128` to `atomic_store` when
            // defined in the same block.
            let clif = native.clif.as_deref().expect("CLIF emitted");
            let atomic_loads = clif.matches("atomic_load.i128").count();
            let atomic_stores = clif
                .lines()
                .filter(|line| {
                    let t = line.trim();
                    t.starts_with("atomic_store ") || t.starts_with("atomic_store.i128 ")
                })
                .count();
            assert!(
                atomic_loads >= 4,
                "expected >= 4 `atomic_load.i128` (field, cell, tuple, global) for {triple}, got {atomic_loads}\n{clif}"
            );
            assert!(
                atomic_stores >= 4,
                "expected >= 4 128-bit `atomic_store` (field, cell, tuple, global) for {triple}, got {atomic_stores}\n{clif}"
            );

            // Verify per-function that stack-slot out/args buffers stay plain non-atomic
            // loads/stores: no SSA value defined by `stack_addr` is ever passed to
            // `atomic_load` or `atomic_store`.
            let mut total_stack_addrs = 0usize;
            let mut fn_stack_addrs: Vec<&str> = Vec::new();
            for line in clif.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("function ") {
                    fn_stack_addrs.clear();
                } else if let Some((lhs, rhs)) = trimmed.split_once(" = ") {
                    if rhs.starts_with("stack_addr.") {
                        fn_stack_addrs.push(lhs.trim());
                        total_stack_addrs += 1;
                    }
                }
                if trimmed.contains("atomic_load") || trimmed.contains("atomic_store") {
                    for sa in &fn_stack_addrs {
                        assert!(
                            !trimmed.ends_with(sa) && !trimmed.contains(&format!("{sa},")),
                            "stack slot address {sa} must stay plain load/store, not atomic: `{trimmed}`"
                        );
                    }
                }
            }
            assert!(
                total_stack_addrs > 0,
                "expected stack_addr for runtime out/args buffers in CLIF for {triple}"
            );

            // Also verify target-native 128-bit atomic VCode instructions in disassembly.
            let disasm = native.disassembly.as_deref().expect("disassembly emitted");
            if triple == "aarch64-apple-darwin" {
                assert!(
                    disasm.contains("dmb ishst ; stp ")
                        && disasm.lines().any(|l| {
                            let t = l.trim();
                            t.starts_with("ldp ") && t.ends_with(']') && !t.contains("[sp")
                        }),
                    "expected Apple Silicon relaxed FEAT_LSE2 bare `ldp` / `dmb ishst ; stp` in disassembly for {triple}\n{disasm}"
                );
                assert!(
                    !disasm.contains("dmb ish ")
                        && !disasm.contains("dmb ishld")
                        && !disasm.contains("load_acquire_128")
                        && !disasm.contains("store_release_128"),
                    "Apple Silicon relaxed heap slots must emit zero SeqCst `dmb ish`/`dmb ishld` and zero LL/SC `ldaxp`/`stxp` for {triple}\n{disasm}"
                );
            } else if triple.starts_with("aarch64-") {
                // NB-73: Non-Darwin AArch64 targets default to portable `has_lse2 = false`
                // regardless of host CPU.
                assert!(
                    disasm.contains("load_acquire_128") && disasm.contains("store_release_128"),
                    "expected portable aarch64 `load_acquire_128`/`store_release_128` in disassembly for {triple}\n{disasm}"
                );
            } else {
                // NB-73: x86_64 targets default to portable `has_avx = false` (`cmpxchg16b`)
                // regardless of host CPU.
                assert!(
                    disasm.contains("cmpxchg16b") && !disasm.contains("vmovdqa"),
                    "expected portable x86_64 `cmpxchg16b` (no AVX `vmovdqa`) in disassembly for {triple}\n{disasm}"
                );
            }
        }
    }

    #[test]
    fn verifies_lse2_and_avx_i128_atomic_vcode_and_machine_bytes() {
        let program = atomic_slots_program();
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: false,
            emit_disassembly: true,
        };

        // 1. AArch64 Apple Silicon (`aarch64-apple-darwin`): relaxed FEAT_LSE2 heap slots.
        let darwin = compile(
            &program,
            &roots,
            None,
            &TargetTriple("aarch64-apple-darwin".to_string()),
            &opts,
        )
        .expect("compile aarch64-apple-darwin");
        let darwin_disasm = darwin.disassembly.as_deref().expect("disassembly emitted");
        let lse2_relaxed_loads = darwin_disasm
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("ldp ") && t.ends_with(']') && !t.contains("[sp")
            })
            .count();
        let lse2_pub_stores = darwin_disasm
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("dmb ishst ; stp ") && t.ends_with(']')
            })
            .count();
        assert!(
            lse2_relaxed_loads >= 4,
            "expected >= 4 relaxed FEAT_LSE2 bare `ldp` loads on aarch64-apple-darwin, got {lse2_relaxed_loads}\n{darwin_disasm}"
        );
        assert!(
            lse2_pub_stores >= 4,
            "expected >= 4 publication-safe FEAT_LSE2 `dmb ishst ; stp` stores on aarch64-apple-darwin, got {lse2_pub_stores}\n{darwin_disasm}"
        );
        assert!(
            !darwin_disasm.contains("dmb ish ")
                && !darwin_disasm.contains("dmb ish\n")
                && !darwin_disasm.contains("dmb ishld")
                && !darwin_disasm.contains("load_acquire_128")
                && !darwin_disasm.contains("store_release_128"),
            "aarch64-apple-darwin relaxed heap slots must emit zero SeqCst `dmb ish`/`dmb ishld` and zero LL/SC 128-bit atomics\n{darwin_disasm}"
        );

        // Verify exact encoded ARM64 machine words in the emitted Mach-O object:
        // - `dmb ish`   = 0xD503_3BBF
        // - `dmb ishst` = 0xD503_3ABF
        // - `dmb ishld` = 0xD503_39BF
        // - 64-bit signed-offset `ldp rt1, rt2, [rn, #0]`: top 17 bits = 0xA940_0000 (mask 0xFFFF_8000)
        // - 64-bit signed-offset `stp rt1, rt2, [rn, #0]`: top 17 bits = 0xA900_0000 (mask 0xFFFF_8000)
        let dmb_ish: u32 = 0xD503_3BBF;
        let dmb_ishst: u32 = 0xD503_3ABF;
        let dmb_ishld: u32 = 0xD503_39BF;
        let words: Vec<u32> = darwin
            .object
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        let encoded_lse2_relaxed_loads = words
            .windows(3)
            .filter(|w| {
                let is_ldp_zero = (w[1] & 0xFFFF_8000) == 0xA940_0000;
                let rt1 = w[1] & 0x1F;
                let rn = (w[1] >> 5) & 0x1F;
                let rt2 = (w[1] >> 10) & 0x1F;
                is_ldp_zero
                    && rt1 != rt2
                    && rn != 31
                    && w[0] != dmb_ish
                    && w[2] != dmb_ishld
                    && w[2] != dmb_ish
            })
            .count();
        let encoded_lse2_pub_stores = words
            .windows(3)
            .filter(|w| w[0] == dmb_ishst && (w[1] & 0xFFFF_8000) == 0xA900_0000 && w[2] != dmb_ish)
            .count();
        assert!(
            encoded_lse2_relaxed_loads >= 4,
            "expected >= 4 encoded bare `ldp rt1, rt2, [rn]` loads (no dmb ish/ishld) in Mach-O bytes, found {encoded_lse2_relaxed_loads}"
        );
        assert!(
            encoded_lse2_pub_stores >= 4,
            "expected >= 4 encoded `dmb ishst ; stp rt1, rt2, [rn]` stores (no trailing dmb ish) in Mach-O bytes, found {encoded_lse2_pub_stores}"
        );

        // 2. Portable AArch64 Linux (`aarch64-unknown-linux-gnu` without `has_lse2`):
        //    falls back to LL/SC `load_acquire_128` / `store_release_128` (`ldaxp`/`stxp`).
        let linux_arm64_overrides: &[(&str, &str)] =
            if cfg!(all(target_arch = "aarch64", target_os = "linux")) {
                &[("has_lse2", "false")]
            } else {
                &[]
            };
        let linux_arm64 = codegen::compile_program_with_isa_overrides(
            &program,
            &roots,
            None,
            &TargetTriple("aarch64-unknown-linux-gnu".to_string()),
            opts,
            linux_arm64_overrides,
        )
        .expect("compile aarch64-unknown-linux-gnu");
        let linux_arm64_disasm = linux_arm64
            .disassembly
            .as_deref()
            .expect("disassembly emitted");
        assert!(
            linux_arm64_disasm.contains("load_acquire_128")
                && linux_arm64_disasm.contains("store_release_128"),
            "portable aarch64-unknown-linux-gnu must fall back to LL/SC `load_acquire_128`/`store_release_128`\n{linux_arm64_disasm}"
        );
        assert!(
            !linux_arm64_disasm.contains("dmb ish ; ldp ")
                && !linux_arm64_disasm.contains("dmb ish ; stp ")
                && !linux_arm64_disasm.contains("dmb ishst ; stp "),
            "portable aarch64-unknown-linux-gnu without LSE2 must not emit LSE2 `ldp`/`stp` atomics\n{linux_arm64_disasm}"
        );

        // 3. x86_64 with `has_avx = true`: relaxed VEX `vmovdqa` loads & stores with ZERO `mfence`.
        let x64_avx = codegen::compile_program_with_isa_overrides(
            &program,
            &roots,
            None,
            &TargetTriple("x86_64-unknown-linux-gnu".to_string()),
            opts,
            &[("has_avx", "true")],
        )
        .expect("compile x86_64 +avx");
        let x64_avx_disasm = x64_avx.disassembly.as_deref().expect("disassembly emitted");
        let vmovdqa_count = x64_avx_disasm.matches("vmovdqa ").count();
        assert!(
            vmovdqa_count >= 8,
            "expected >= 8 VEX `vmovdqa` instructions (4 loads + 4 stores) on x86_64 +avx, got {vmovdqa_count}\n{x64_avx_disasm}"
        );
        assert!(
            x64_avx_disasm.contains("vmovq ")
                && x64_avx_disasm.contains("vpextrq ")
                && x64_avx_disasm.contains("vpunpcklqdq "),
            "expected VEX `vmovq`, `vpextrq`, `vpunpcklqdq` on x86_64 +avx\n{x64_avx_disasm}"
        );
        assert!(
            !x64_avx_disasm.contains("mfence"),
            "x86_64 +avx relaxed 128-bit atomic loads/stores must emit zero `mfence` (x86-TSO)\n{x64_avx_disasm}"
        );
        assert!(
            !x64_avx_disasm.contains("cmpxchg16b"),
            "x86_64 +avx 128-bit atomic load/store must emit zero `cmpxchg16b`\n{x64_avx_disasm}"
        );
        assert!(
            !x64_avx_disasm.contains("vmovdqu"),
            "x86_64 +avx 128-bit atomic load/store must use aligned `vmovdqa`, never `vmovdqu`\n{x64_avx_disasm}"
        );
        // Verify VEX-encoded `vmovdqa` load (opcode 0x6F) and store (opcode 0x7F) appear in ELF bytes.
        let has_vex_vmovdqa_load = x64_avx
            .object
            .windows(3)
            .any(|w| w[0] == 0xC5 && (w[1] & 0x7F) == 0x79 && w[2] == 0x6F)
            || x64_avx.object.windows(4).any(|w| {
                w[0] == 0xC4 && (w[1] & 0x1F) == 0x01 && (w[2] & 0x7F) == 0x79 && w[3] == 0x6F
            });
        let has_vex_vmovdqa_store = x64_avx
            .object
            .windows(3)
            .any(|w| w[0] == 0xC5 && (w[1] & 0x7F) == 0x79 && w[2] == 0x7F)
            || x64_avx.object.windows(4).any(|w| {
                w[0] == 0xC4 && (w[1] & 0x1F) == 0x01 && (w[2] & 0x7F) == 0x79 && w[3] == 0x7F
            });
        assert!(
            has_vex_vmovdqa_load && has_vex_vmovdqa_store,
            "expected VEX-encoded vmovdqa load (0x6F) and store (0x7F) bytes in x86_64 +avx object"
        );

        // 4. x86_64 with `has_avx = false` (baseline portable): falls back to `cmpxchg16b`.
        let x64_baseline = codegen::compile_program_with_isa_overrides(
            &program,
            &roots,
            None,
            &TargetTriple("x86_64-unknown-linux-gnu".to_string()),
            opts,
            &[("has_avx", "false")],
        )
        .expect("compile x86_64 baseline");
        let x64_baseline_disasm = x64_baseline
            .disassembly
            .as_deref()
            .expect("disassembly emitted");
        assert!(
            x64_baseline_disasm.contains("cmpxchg16b"),
            "x86_64 baseline without AVX must fall back to `cmpxchg16b`\n{x64_baseline_disasm}"
        );
        assert!(
            !x64_baseline_disasm.contains("vmovdqa"),
            "x86_64 baseline without AVX must not emit `vmovdqa`\n{x64_baseline_disasm}"
        );
    }

    #[test]
    fn verifies_seqcst_i128_atomics_without_relaxed_flag() {
        use std::str::FromStr;

        use cranelift_codegen::{
            Context,
            control::ControlPlane,
            ir::{AbiParam, Function, InstBuilder, MemFlagsData, Signature, types},
            isa,
            settings::{self, Configurable},
        };
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        use target_lexicon::Triple;

        // Verify `MemFlagsData` `"relaxed"` text Display and `set_by_name` round-trip.
        let mut parsed = MemFlagsData::new();
        assert!(!parsed.relaxed());
        assert_eq!(parsed.set_by_name("relaxed"), Ok(true));
        assert!(parsed.relaxed());
        assert!(parsed.to_string().contains("relaxed"));

        let build_seqcst_fn = |isa: &dyn isa::TargetIsa| {
            let mut sig = Signature::new(isa.default_call_conv());
            sig.params.push(AbiParam::new(types::I64));
            sig.params.push(AbiParam::new(types::I64));
            sig.params.push(AbiParam::new(types::I64));
            sig.returns.push(AbiParam::new(types::I64));
            sig.returns.push(AbiParam::new(types::I64));

            let mut func =
                Function::with_name_signature(cranelift_codegen::ir::UserFuncName::user(0, 0), sig);
            let mut fb_ctx = FunctionBuilderContext::new();
            let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
            let block = builder.create_block();
            builder.append_block_params_for_function_params(block);
            builder.switch_to_block(block);
            builder.seal_block(block);

            let addr = builder.block_params(block)[0];
            let lo = builder.block_params(block)[1];
            let hi = builder.block_params(block)[2];
            let val = builder.ins().iconcat(lo, hi);
            // Non-relaxed `MemFlagsData::trusted()` MUST remain full SeqCst!
            let flags = MemFlagsData::trusted();
            assert!(!flags.relaxed());
            builder.ins().atomic_store(flags, val, addr);
            let loaded = builder.ins().atomic_load(types::I128, flags, addr);
            let (out_lo, out_hi) = builder.ins().isplit(loaded);
            builder.ins().return_(&[out_lo, out_hi]);
            builder.finalize(isa.frontend_config());
            func
        };

        // 1. AArch64 LSE2 non-relaxed -> `dmb ish ; stp ; dmb ish` and `dmb ish ; ldp ; dmb ishld`.
        {
            let mut flag_builder = settings::builder();
            flag_builder.set("opt_level", "speed").unwrap();
            let mut isa_builder =
                isa::lookup(Triple::from_str("aarch64-apple-darwin").unwrap()).unwrap();
            isa_builder.set("has_lse2", "true").unwrap();
            let isa = isa_builder
                .finish(settings::Flags::new(flag_builder))
                .unwrap();

            let mut ctx = Context::for_function(build_seqcst_fn(isa.as_ref()));
            ctx.set_disasm(true);
            let mut ctrl = ControlPlane::default();
            let compiled = ctx.compile(isa.as_ref(), &mut ctrl).unwrap();
            let vcode = compiled.vcode.as_deref().expect("vcode emitted");
            assert!(
                vcode.contains("dmb ish ; ldp ")
                    && vcode.contains(" ; dmb ishld")
                    && vcode.contains("dmb ish ; stp ")
                    && vcode.contains(" ; dmb ish"),
                "non-relaxed AArch64 LSE2 must emit full SeqCst fences\n{vcode}"
            );
            assert!(
                !vcode.contains("dmb ishst"),
                "non-relaxed AArch64 LSE2 must not weaken store to `dmb ishst`\n{vcode}"
            );

            let dmb_ish: u32 = 0xD503_3BBF;
            let dmb_ishld: u32 = 0xD503_39BF;
            let words: Vec<u32> = compiled
                .buffer
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&c| u32::from_le_bytes(c))
                .collect();
            assert!(
                words.windows(3).any(|w| {
                    let is_ldp_zero = (w[1] & 0xFFFF_8000) == 0xA940_0000;
                    let rt1 = w[1] & 0x1F;
                    let rt2 = (w[1] >> 10) & 0x1F;
                    w[0] == dmb_ish && is_ldp_zero && rt1 != rt2 && w[2] == dmb_ishld
                }),
                "expected encoded `dmb ish ; ldp ; dmb ishld` in SeqCst AArch64 LSE2 code"
            );
            assert!(
                words.windows(3).any(|w| {
                    w[0] == dmb_ish && (w[1] & 0xFFFF_8000) == 0xA900_0000 && w[2] == dmb_ish
                }),
                "expected encoded `dmb ish ; stp ; dmb ish` in SeqCst AArch64 LSE2 code"
            );
        }

        // 2. x86_64 AVX non-relaxed -> VEX `vmovdqa` load & store WITH `mfence`.
        {
            let mut flag_builder = settings::builder();
            flag_builder.set("opt_level", "speed").unwrap();
            let mut isa_builder =
                isa::lookup(Triple::from_str("x86_64-unknown-linux-gnu").unwrap()).unwrap();
            isa_builder.set("has_cmpxchg16b", "true").unwrap();
            isa_builder.set("has_avx", "true").unwrap();
            let isa = isa_builder
                .finish(settings::Flags::new(flag_builder))
                .unwrap();

            let mut ctx = Context::for_function(build_seqcst_fn(isa.as_ref()));
            ctx.set_disasm(true);
            let mut ctrl = ControlPlane::default();
            let compiled = ctx.compile(isa.as_ref(), &mut ctrl).unwrap();
            let vcode = compiled.vcode.as_deref().expect("vcode emitted");
            assert!(
                vcode.matches("vmovdqa ").count() >= 2 && vcode.contains("mfence"),
                "non-relaxed x86_64 AVX must emit `vmovdqa` + `mfence` (SeqCst)\n{vcode}"
            );
            assert!(
                !vcode.contains("cmpxchg16b"),
                "x86_64 AVX SeqCst load/store must not fall back to `cmpxchg16b`\n{vcode}"
            );
        }
    }

    /// Regression test for `x86_64` portable `cmpxchg16b` (`Inst::Atomic128XchgSeq`)
    /// when both 64-bit halves of an `i128` `atomic_store` / `atomic_rmw(Xchg)` share
    /// the SAME SSA vreg (e.g. `Value::int(2)` = `[2, 2]`, `Value::bool(true)` = `[1, 1]`,
    /// `Value::NULL` = `[0, 0]`).
    ///
    /// Previously `Atomic128XchgSeq` collected `operand_low` (`rbx`) and `operand_high`
    /// (`rcx`) with `reg_fixed_late_use`, causing regalloc2 to emit `movq %rcx, %rbx`
    /// AFTER the `lock cmpxchg16b` loop instead of before it — storing whatever stale
    /// value happened to be in `%rbx` as the low 64-bit `ValueHeader` word!
    #[test]
    fn verifies_x64_cmpxchg16b_atomic_store_with_duplicate_halves() {
        use std::str::FromStr;

        use cranelift_codegen::{
            Context,
            control::ControlPlane,
            ir::{AbiParam, AtomicRmwOp, Function, InstBuilder, MemFlagsData, Signature, types},
            isa,
            settings::{self, Configurable},
        };
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        use target_lexicon::Triple;

        let mut flag_builder = settings::builder();
        flag_builder.set("opt_level", "speed").unwrap();
        flag_builder.set("enable_verifier", "true").unwrap();
        flag_builder.set("regalloc_checker", "true").unwrap();
        let mut isa_builder =
            isa::lookup(Triple::from_str("x86_64-unknown-linux-gnu").unwrap()).unwrap();
        isa_builder.set("has_cmpxchg16b", "true").unwrap();
        isa_builder.set("has_avx", "false").unwrap();
        let isa = isa_builder
            .finish(settings::Flags::new(flag_builder))
            .unwrap();

        // Case 1: `atomic_store` of `iconcat(x, x)` where `x` is a single shared SSA vreg
        // (matching `Value::int(2)` = `[TAG_INT=2, 2]` after GVN).
        {
            let mut sig = Signature::new(isa.default_call_conv());
            sig.params.push(AbiParam::new(types::I64)); // addr
            sig.params.push(AbiParam::new(types::I64)); // shared half `x`
            sig.returns.push(AbiParam::new(types::I64)); // keep `x` live across store

            let mut func =
                Function::with_name_signature(cranelift_codegen::ir::UserFuncName::user(0, 0), sig);
            let mut fb_ctx = FunctionBuilderContext::new();
            let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
            let block = builder.create_block();
            builder.append_block_params_for_function_params(block);
            builder.switch_to_block(block);
            builder.seal_block(block);

            let addr = builder.block_params(block)[0];
            let x = builder.block_params(block)[1];
            let dup = builder.ins().iconcat(x, x);
            builder
                .ins()
                .atomic_store(MemFlagsData::trusted().with_relaxed(true), dup, addr);
            builder.ins().return_(&[x]);
            builder.finalize(isa.frontend_config());

            let mut ctx = Context::for_function(func);
            ctx.set_disasm(true);
            let mut ctrl = ControlPlane::default();
            let compiled = ctx.compile(isa.as_ref(), &mut ctrl).unwrap();
            let vcode = compiled.vcode.as_deref().expect("vcode emitted");

            let atomic_pos = vcode
                .find("atomically {")
                .unwrap_or_else(|| panic!("expected Atomic128XchgSeq in vcode:\n{vcode}"));
            let before = &vcode[..atomic_pos];
            let after_line_start = vcode[atomic_pos..]
                .find('\n')
                .map_or(vcode.len(), |n| atomic_pos + n);
            let after = &vcode[after_line_start..];

            assert!(
                before.contains("%rbx") && before.contains("%rcx"),
                "both %rbx and %rcx must be initialized BEFORE Atomic128XchgSeq:\n{vcode}"
            );
            assert!(
                !after.contains("movq %rcx, %rbx") && !after.contains("movq %rbx, %rcx"),
                "regalloc2 must NOT emit %rbx/%rcx copy AFTER Atomic128XchgSeq:\n{vcode}"
            );
        }

        // Case 2: `atomic_rmw(Xchg)` of `iconcat(x, x)` where `addr` itself is also `x`
        // (self-referential store + live return value from `rax`/`rdx`), verified by `regalloc_checker`.
        {
            let mut sig = Signature::new(isa.default_call_conv());
            sig.params.push(AbiParam::new(types::I64)); // addr == x
            sig.returns.push(AbiParam::new(types::I64));
            sig.returns.push(AbiParam::new(types::I64));

            let mut func =
                Function::with_name_signature(cranelift_codegen::ir::UserFuncName::user(0, 1), sig);
            let mut fb_ctx = FunctionBuilderContext::new();
            let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
            let block = builder.create_block();
            builder.append_block_params_for_function_params(block);
            builder.switch_to_block(block);
            builder.seal_block(block);

            let x = builder.block_params(block)[0];
            let dup = builder.ins().iconcat(x, x);
            let old = builder.ins().atomic_rmw(
                types::I128,
                MemFlagsData::trusted(),
                AtomicRmwOp::Xchg,
                x,
                dup,
            );
            let (lo, hi) = builder.ins().isplit(old);
            builder.ins().return_(&[lo, hi]);
            builder.finalize(isa.frontend_config());

            let mut ctx = Context::for_function(func);
            ctx.set_disasm(true);
            let mut ctrl = ControlPlane::default();
            let compiled = ctx.compile(isa.as_ref(), &mut ctrl).unwrap();
            let vcode = compiled.vcode.as_deref().expect("vcode emitted");

            let atomic_pos = vcode
                .find("atomically {")
                .unwrap_or_else(|| panic!("expected Atomic128XchgSeq in vcode:\n{vcode}"));
            let before = &vcode[..atomic_pos];
            assert!(
                before.contains("%rbx") && before.contains("%rcx"),
                "both %rbx and %rcx must be initialized BEFORE Atomic128XchgSeq:\n{vcode}"
            );
        }
    }

    /// Companion test covering:
    /// - `Place::Capture` atomic read & write inside a closure lambda
    /// - `StatementKind::FreshCell { carry_value: true }` atomic cell load
    /// - `BoundMethodObject::receiver` atomic load inside `lower_indirect_call`
    /// - an `atomic_load.i128` result kept live across a GC safepoint call so
    ///   Cranelift records an `i128 @ ss...` stack-map entry (encoded with `STACK_MAP_VALUE`).
    #[test]
    fn compiles_closure_capture_bound_method_and_safepoint_stack_map_for_atomic_load() {
        let class_id = TypeDefId::new(0);
        let method_fid = FuncId::new(1);

        let local_decl = |ty: RuntimeTy, is_captured: bool| LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured,
            maybe_omitted: false,
            checked_unknown: false,
        };

        // Lambda 0: reads & writes `Place::Deref(CellId::Capture(0))` atomically.
        let mut lam_bb0 = BasicBlock::new(BlockId(0));
        lam_bb0.statements = vec![
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Use(Operand::Copy(Place::Deref(CellId::Capture(0)))),
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Deref(CellId::Capture(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(99))),
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Copy(Place::Local(Local(1)))),
                },
                span: None,
            },
        ];
        lam_bb0.terminator = Some(Terminator::Return);

        let lambda_fn = MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![lam_bb0],
                entry: BlockId(0),
                locals: vec![
                    local_decl(RuntimeTy::Int, false),
                    local_decl(RuntimeTy::Int, false),
                ],
                captures: vec![Some(RuntimeTy::Int)],
            }),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::positional(0),
            signature: None,
            origin: baml_bcu::mir::FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        };

        // Method `Boxed.get_val(self) -> int` (FuncId(1)): reads `self.val`.
        let mut meth_bb0 = BasicBlock::new(BlockId(0));
        meth_bb0.statements = vec![Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Copy(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })),
            },
            span: None,
        }];
        meth_bb0.terminator = Some(Terminator::Return);

        let method_func = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("boxed_get_val"))),
            file: None,
            body: MirFunction {
                arity: 1,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![meth_bb0],
                    entry: BlockId(0),
                    locals: vec![
                        local_decl(RuntimeTy::Int, false),
                        local_decl(RuntimeTy::Class(class_id, Box::new([])), false),
                    ],
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(1),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        // Main function (FuncId(0)):
        // _0: int (ret)
        // _1: Boxed
        // _2: int (captured cell)
        // _3: int (result of atomic field load kept live across safepoint calls!)
        // _4: Unknown (closure)
        // _5: Unknown (bound method)
        // _6: int (result of indirect CallValue on bound method)
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: class_id,
                            type_arg_templates: Vec::new(),
                            finalizable: false,
                        },
                        fields: vec![Operand::Constant(Constant::Int(7))],
                    },
                },
                span: None,
            },
            // Atomic load of `_1.val` into `_3`; `_3` stays live across `FreshCell`,
            // `MakeClosure`, `MakeBoundMethod`, and `CallValue` safepoints!
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(3)),
                    value: Rvalue::Use(Operand::Copy(Place::Field {
                        base: Box::new(Place::Local(Local(1))),
                        field: 0,
                    })),
                },
                span: None,
            },
            // Allocate cell `_2`, write it, then `FreshCell { carry_value: true }`
            // (exercises `load_value_atomic` on `CellObject::value`!).
            Statement {
                kind: StatementKind::FreshCell {
                    local: Local(2),
                    carry_value: false,
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Deref(CellId::Local(Local(2))),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(12))),
                },
                span: None,
            },
            Statement {
                kind: StatementKind::FreshCell {
                    local: Local(2),
                    carry_value: true,
                },
                span: None,
            },
            // Build closure referencing `lambda_idx = 0` so the lambda is reachable & lowered.
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(4)),
                    value: Rvalue::MakeClosure {
                        lambda_idx: 0,
                        captures: vec![Operand::Copy(Place::Local(Local(2)))],
                        type_arg_templates: Vec::new(),
                    },
                },
                span: None,
            },
            // Build bound method on `_1` and invoke via `Terminator::CallValue`
            // (exercises `load_value_atomic` on `BoundMethodObject::receiver` in `lower_indirect_call`!).
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(5)),
                    value: Rvalue::MakeBoundMethod {
                        func: method_fid,
                        receiver: Operand::Copy(Place::Local(Local(1))),
                        frame: BoundFrame::Receiver,
                    },
                },
                span: None,
            },
        ];
        bb0.terminator = Some(Terminator::CallValue {
            has_trace: false,
            layout: CallLayout::positional(0),
            callee: Operand::Copy(Place::Local(Local(5))),
            args: Vec::new(),
            destination: Place::Local(Local(6)),
            target: BlockId(1),
            unwind: None,
        });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.statements = vec![Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(3))),
                    right: Operand::Copy(Place::Local(Local(6))),
                },
            },
            span: None,
        }];
        bb1.terminator = Some(Terminator::Return);

        let main_func = LocalFunc {
            key: FuncKey::Free(WireName::own(
                Vec::new(),
                Name::new("exercise_capture_bm_and_safepoint"),
            )),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![bb0, bb1],
                    entry: BlockId(0),
                    locals: vec![
                        local_decl(RuntimeTy::Int, false),
                        local_decl(RuntimeTy::Class(class_id, Box::new([])), false),
                        local_decl(RuntimeTy::Int, true),
                        // Kept `Unknown` (boxed GC-tracked `I128`) so the test verifies
                        // `atomic_load.i128` values live across safepoints enter `stack_map`.
                        local_decl(RuntimeTy::Unknown, false),
                        local_decl(RuntimeTy::Unknown, false),
                        local_decl(RuntimeTy::Unknown, false),
                        local_decl(RuntimeTy::Int, false),
                    ],
                    captures: Vec::new(),
                }),
                lambdas: vec![lambda_fn],
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let class_def = LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("Boxed"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: vec![LocalClassField {
                    name: Name::new("val"),
                    ty: RuntimeTy::Int,
                    template: TyTemplate::Int,
                    description: None,
                    alias: None,
                    docstring: None,
                    skip: false,
                    stream_done: false,
                    must_exist: true,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                }],
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 0,
                methods: vec![(Name::new("get_val"), method_fid)],
                cleanup: None,
            }),
        };

        let pkg = LinkedPackage {
            idx: PackageIdx::new(0),
            display_name: Name::new("capture_bm_pkg"),
            kind: PackageKind::Ordinary,
            edges: Vec::new(),
            meta_digest: Digest::default(),
            module_digest: Digest::default(),
            meta: BcuMeta {
                claimed: ClaimedIdentity::default(),
                compiler_version: String::new(),
                dependencies: Vec::new(),
                rows: PackageInterface::default(),
            },
            file_range: 0..0,
            type_def_range: 0..1,
            global_range: 0..0,
            func_range: 0..2,
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
        };

        let program = LinkedMirProgram {
            packages: vec![pkg],
            init_order: Vec::new(),
            root_package: PackageIdx::new(0),
            files: Vec::new(),
            type_defs: vec![(PackageIdx::new(0), class_def)],
            globals: Vec::new(),
            funcs: vec![
                (PackageIdx::new(0), main_func),
                (PackageIdx::new(0), method_func),
            ],
            impl_rules: Vec::new(),
            well_known_types: Vec::new(),
        };

        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: false,
        };

        for triple in [
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "x86_64-pc-windows-msvc",
        ] {
            let native = compile(
                &program,
                &roots,
                None,
                &TargetTriple(triple.to_string()),
                &opts,
            )
            .unwrap_or_else(|e| panic!("failed to compile for {triple}: {e}"));
            let clif = native.clif.as_deref().expect("CLIF emitted");

            // Expected atomic_load.i128 sites across the 3 compiled MIR functions:
            // - main: 1 field read + 1 FreshCell(carry_value=true) + 1 BoundMethodObject::receiver = 3
            // - lambda: 1 Place::Capture(0) read = 1
            // - method: 1 field read = 1
            // Total >= 5 `atomic_load.i128`!
            let atomic_loads = clif.matches("atomic_load.i128").count();
            assert!(
                atomic_loads >= 5,
                "expected >= 5 `atomic_load.i128` (field, FreshCell carry, BoundMethod receiver, Capture, method field) for {triple}, got {atomic_loads}\n{clif}"
            );

            // Expected 128-bit atomic_store sites:
            // - main: 1 Place::Deref write
            // - lambda: 1 Place::Capture(0) write
            // Total >= 2!
            let atomic_stores = clif
                .lines()
                .filter(|line| {
                    let t = line.trim();
                    t.starts_with("atomic_store ") || t.starts_with("atomic_store.i128 ")
                })
                .count();
            assert!(
                atomic_stores >= 2,
                "expected >= 2 128-bit `atomic_store` (Deref + Capture) for {triple}, got {atomic_stores}\n{clif}"
            );

            // Verify that an `atomic_load.i128` result kept live across a safepoint call
            // is spilled to a stack-map-tracked `i128` slot (which `codegen.rs` encodes
            // with `STACK_MAP_VALUE` into `baml_stack_maps`):
            // Look for `vX = atomic_load.i128 ...` followed by `store ... vX, vAddr`
            // (where `vAddr = stack_addr.i64 ssK`) AND `stack_map=[... i128 @ ssK+0 ...]`.
            let mut atomic_load_vals: Vec<&str> = Vec::new();
            let mut stack_addr_to_slot: Vec<(&str, &str)> = Vec::new();
            let mut atomic_load_spill_slots: Vec<&str> = Vec::new();
            let mut has_tracked_atomic_load_at_safepoint = false;

            for line in clif.lines() {
                let t = line.trim();
                if t.starts_with("function ") {
                    atomic_load_vals.clear();
                    stack_addr_to_slot.clear();
                    atomic_load_spill_slots.clear();
                    continue;
                }
                if let Some((lhs, rhs)) = t.split_once(" = ") {
                    let lhs = lhs.trim();
                    if rhs.starts_with("atomic_load.i128 ") {
                        atomic_load_vals.push(lhs);
                    } else if let Some(slot) = rhs.strip_prefix("stack_addr.i64 ") {
                        stack_addr_to_slot.push((lhs, slot.trim()));
                    }
                } else if t.starts_with("store ") || t.starts_with("store.i128 ") {
                    for &val in &atomic_load_vals {
                        for &(addr, slot) in &stack_addr_to_slot {
                            if t.contains(&format!(" {val}, {addr}")) {
                                atomic_load_spill_slots.push(slot);
                            }
                        }
                    }
                }
                if t.contains("stack_map=[") {
                    for &slot in &atomic_load_spill_slots {
                        if t.contains(&format!("i128 @ {slot}+0")) {
                            has_tracked_atomic_load_at_safepoint = true;
                        }
                    }
                }
            }
            assert!(
                has_tracked_atomic_load_at_safepoint,
                "expected `atomic_load.i128` result to be spilled and recorded as `i128 @ ssN+0` in a call `stack_map=[...]` for {triple}\n{clif}"
            );
        }
    }

    #[test]
    fn emits_prologue_and_loop_backedge_safepoint_polls() {
        // 1. Call-free, loop-free leaf function must skip the prologue safepoint check.
        let leaf = minimal_int_program(7);
        let leaf_roots = CompileRoots::root_package(&leaf);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: true,
            emit_disassembly: false,
        };
        let leaf_obj =
            compile(&leaf, &leaf_roots, None, &TargetTriple::host(), &opts).expect("compile leaf");
        let leaf_clif = leaf_obj.clif.as_deref().expect("CLIF emitted");
        let leaf_tail_fn = leaf_clif
            .split("function ")
            .find(|chunk| chunk.contains(" tail {"))
            .expect("leaf tail function in CLIF");
        assert!(
            !leaf_tail_fn.contains("get_frame_pointer") && !leaf_tail_fn.contains("call fn"),
            "tiny call-free, loop-free leaf should skip safepoint poll:\nfunction {leaf_tail_fn}"
        );

        // 2. Loop function must emit BOTH prologue (`get_frame_pointer` + `ult`,
        //    calling `baml_rt_safepoint_or_overflow`) and backedge (`slt ..., 0`,
        //    calling `baml_rt_safepoint_poll`).
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(0))),
            },
            span: None,
        });
        bb0.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Lt,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(0))),
                    right: Operand::Constant(Constant::Int(100)),
                },
            },
            span: None,
        });
        bb1.terminator = Some(Terminator::Branch {
            condition: Operand::Copy(Place::Local(Local(1))),
            then_block: BlockId(2),
            else_block: BlockId(3),
        });

        let mut bb2 = BasicBlock::new(BlockId(2));
        bb2.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::BinaryOp {
                    op: BinOp::Add,
                    kind: OperandKind::Int,
                    left: Operand::Copy(Place::Local(Local(0))),
                    right: Operand::Constant(Constant::Int(1)),
                },
            },
            span: None,
        });
        bb2.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb3 = BasicBlock::new(BlockId(3));
        bb3.terminator = Some(Terminator::Return);

        let loop_body = MirFunctionBody {
            blocks: vec![bb0, bb1, bb2, bb3],
            entry: BlockId(0),
            locals: vec![
                LocalDecl {
                    name: Some(Name::new("i")),
                    ty: RuntimeTy::Int,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
                LocalDecl {
                    name: Some(Name::new("cond")),
                    ty: RuntimeTy::Bool,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
            ],
            captures: Vec::new(),
        };

        let mut loop_program = minimal_int_program(0);
        loop_program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(loop_body);
        let loop_roots = CompileRoots::root_package(&loop_program);
        let loop_obj = compile(
            &loop_program,
            &loop_roots,
            None,
            &TargetTriple::host(),
            &opts,
        )
        .expect("compile tight_loop");
        let loop_clif = loop_obj.clif.as_deref().expect("CLIF emitted");

        let loop_tail_fn = loop_clif
            .split("function ")
            .find(|chunk| chunk.contains(" tail {"))
            .expect("tight_loop tail function in CLIF");

        // Function declares safepoint stubs for prologue (`baml_rt_safepoint_or_overflow`)
        // and backedge (`baml_rt_safepoint_poll`) and emits at least 2 calls.
        let sp_calls = loop_tail_fn
            .lines()
            .filter(|l| l.trim().starts_with("call fn"))
            .count();
        assert!(
            loop_tail_fn.contains("get_frame_pointer.i64"),
            "expected prologue frame pointer check in tight_loop CLIF:\nfunction {loop_tail_fn}"
        );
        assert!(
            loop_tail_fn.contains("icmp ult "),
            "expected prologue unsigned `< stack_limit` check in tight_loop CLIF:\nfunction {loop_tail_fn}"
        );
        assert!(
            loop_tail_fn.contains("icmp slt "),
            "expected backedge signed `< 0` safepoint check in tight_loop CLIF:\nfunction {loop_tail_fn}"
        );
        assert!(
            sp_calls >= 2,
            "expected >= 2 safepoint calls (prologue + backedge) in tight_loop CLIF, got {sp_calls}:\nfunction {loop_tail_fn}"
        );
        assert!(
            loop_obj
                .object
                .windows(b"baml_rt_safepoint_or_overflow".len())
                .any(|w| w == b"baml_rt_safepoint_or_overflow"),
            "expected `baml_rt_safepoint_or_overflow` symbol in compiled object"
        );
        assert!(
            loop_obj
                .object
                .windows(b"baml_rt_safepoint_poll".len())
                .any(|w| w == b"baml_rt_safepoint_poll"),
            "expected `baml_rt_safepoint_poll` symbol in compiled object"
        );
    }

    #[test]
    fn nb17_anchor_stub_traps_when_unanchored() {
        let program = minimal_int_program(1);
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            emit_clif: true,
            ..CompileOptions::default()
        };
        let obj = compile(&program, &roots, None, &TargetTriple::host(), &opts).expect("compile");
        let clif = obj.clif.as_deref().expect("CLIF emitted");

        // Every anchor stub has a cold `unanchored_bb` that traps (`trap user1`)
        // instead of silently calling the runtime function unanchored.
        let anchor_fn = clif
            .split("function ")
            .find(|chunk| chunk.contains("brif") && chunk.contains("trap user1"))
            .expect("expected anchor stub with `trap user1` in CLIF");
        let call_count = anchor_fn
            .lines()
            .filter(|l| l.trim().contains("call fn"))
            .count();
        assert_eq!(
            call_count, 1,
            "anchor stub must only call the runtime function on the anchored path:\nfunction {anchor_fn}"
        );

        // `NB-93`/`NB-94`: anchor stub increments `worker.ext.rust_depth` (`+OS_WORKER_RUST_DEPTH_OFFSET`)
        // before calling the runtime function and restores the previous depth immediately after.
        let rd_off = format!("+{}", bex2_abi::OS_WORKER_RUST_DEPTH_OFFSET);
        let lines: Vec<&str> = anchor_fn.lines().collect();
        let call_idx = lines
            .iter()
            .position(|l| l.trim().contains("call fn"))
            .expect("call instruction in anchor stub");
        let load_before = lines[..call_idx]
            .iter()
            .any(|l| l.contains("load.i32") && l.contains(&rd_off));
        let inc_before = lines[..call_idx]
            .iter()
            .any(|l| l.contains("iadd") && l.contains("= 1"));
        let store_before = lines[..call_idx]
            .iter()
            .any(|l| l.contains("store") && l.contains(&rd_off));
        let restore_after = lines[call_idx + 1..]
            .iter()
            .any(|l| l.contains("store") && l.contains(&rd_off));
        assert!(
            load_before && inc_before && store_before && restore_after,
            "anchor stub must bump rust_depth ({rd_off}) before call and restore after:\nfunction {anchor_fn}"
        );
    }

    #[test]
    fn nb37_unwind_handler_without_landing_returns_compile_error() {
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.unwind = Some(BlockId(1));
        bb0.terminator = Some(Terminator::Throw {
            value: Operand::Constant(Constant::Int(1)),
        });

        let mut bb1 = BasicBlock::new(BlockId(1));
        // Deliberately omit `bb1.landing = Some(...)`!
        bb1.terminator = Some(Terminator::Return);

        let mut program = minimal_int_program(0);
        program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![LocalDecl {
                name: None,
                ty: RuntimeTy::Int,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
            captures: Vec::new(),
        });
        let roots = CompileRoots::root_package(&program);
        let err = compile(
            &program,
            &roots,
            None,
            &TargetTriple::host(),
            &CompileOptions::default(),
        )
        .expect_err("expected compile error for landing-less unwind handler");
        assert!(
            matches!(err, CompileError::UnsupportedMir(ref u) if u.construct == "UnwindHandler"),
            "expected UnsupportedMir(UnwindHandler), got {err:?}"
        );
    }

    #[test]
    fn nb79_c_abi_bool_returns_have_uext() {
        let program = minimal_int_program(1);
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            emit_clif: true,
            ..CompileOptions::default()
        };
        let obj = compile(&program, &roots, None, &TargetTriple::host(), &opts).expect("compile");
        let clif = obj.clif.as_deref().expect("CLIF emitted");

        // `baml_rt_safepoint_or_overflow` returns `bool` (`i8 uext`).
        assert!(
            clif.contains("-> i8 uext"),
            "expected C-ABI bool return signatures to carry `i8 uext` in CLIF:\n{clif}"
        );
    }

    #[test]
    fn nb73_default_targets_use_portable_baseline() {
        let program = atomic_slots_program();
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            emit_disassembly: true,
            ..CompileOptions::default()
        };

        // Default x86_64 target must NOT emit AVX `vmovdqa` without explicit override.
        let x64_obj = compile(
            &program,
            &roots,
            None,
            &TargetTriple("x86_64-unknown-linux-gnu".to_string()),
            &opts,
        )
        .expect("compile x86_64 baseline");
        let x64_disasm = x64_obj.disassembly.as_deref().expect("x64 disasm");
        assert!(
            !x64_disasm.contains("vmovdqa") && x64_disasm.contains("cmpxchg16b"),
            "default x86_64 build must use portable cmpxchg16b (no AVX vmovdqa):\n{x64_disasm}"
        );

        // Default Linux AArch64 target must NOT assume LSE2 single-copy 128-bit `ldp`/`stp`.
        let linux_arm64_obj = compile(
            &program,
            &roots,
            None,
            &TargetTriple("aarch64-unknown-linux-gnu".to_string()),
            &opts,
        )
        .expect("compile linux arm64 baseline");
        let linux_arm64_disasm = linux_arm64_obj
            .disassembly
            .as_deref()
            .expect("arm64 disasm");
        assert!(
            linux_arm64_disasm.contains("load_acquire_128")
                && linux_arm64_disasm.contains("store_release_128"),
            "default aarch64-unknown-linux-gnu build must use LL/SC fallback (has_lse2=false):\n{linux_arm64_disasm}"
        );
    }

    #[test]
    fn nb80_tail_call_frame_invariant_rejects_stack_arg_tail_call() {
        use cranelift_codegen::{
            Context,
            control::ControlPlane,
            ir::{self, AbiParam, InstBuilder, Signature, UserExternalName, types},
            isa::{self, CallConv},
            settings::{self, Configurable},
        };
        use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
        use target_lexicon::Triple;

        let triple = Triple::host();
        let mut flags = settings::builder();
        flags.set("preserve_frame_pointers", "true").unwrap();
        flags.set("enable_pinned_reg", "true").unwrap();
        let isa = isa::lookup(triple)
            .unwrap()
            .finish(settings::Flags::new(flags))
            .unwrap();

        // Caller takes 0 args (`incoming_args_size == 0`), but `return_call`s
        // a callee with 8 I64 params (`tail_args_size > 0`), which violates
        // `fp + 16 == caller_sp`.
        let mut caller_sig = Signature::new(CallConv::Tail);
        caller_sig.returns.push(AbiParam::new(types::I64));

        let mut callee_sig = Signature::new(CallConv::Tail);
        for _ in 0..8 {
            callee_sig.params.push(AbiParam::new(types::I64));
        }
        callee_sig.returns.push(AbiParam::new(types::I64));

        let mut func = ir::Function::with_name_signature(ir::UserFuncName::user(0, 1), caller_sig);
        let callee_sig_ref = func.import_signature(callee_sig);
        let callee_name = func.declare_imported_user_function(UserExternalName::new(0, 2));
        let callee_ref = func.import_function(ir::ExtFuncData {
            name: ir::ExternalName::user(callee_name),
            signature: callee_sig_ref,
            colocated: true,
            patchable: false,
        });

        let mut fb_ctx = FunctionBuilderContext::new();
        {
            let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
            let entry = builder.create_block();
            builder.switch_to_block(entry);
            builder.seal_block(entry);
            let args: Vec<ir::Value> = (0..8)
                .map(|i| builder.ins().iconst(types::I64, i))
                .collect();
            builder.ins().return_call(callee_ref, &args);
            builder.finalize(isa.frontend_config());
        }

        let mut ctx = Context::new();
        ctx.func = func;
        let mut ctrl = ControlPlane::default();
        ctx.compile(isa.as_ref(), &mut ctrl).expect("compile");
        let compiled = ctx.compiled_code().expect("compiled_code");

        let err = codegen::verify_tail_call_frame_invariant(&ctx.func, compiled)
            .expect_err("NB-80 verifier must reject stack-arg tail call");
        assert!(
            matches!(err, CompileError::Codegen(ref msg) if msg.contains("NB-80")),
            "expected NB-80 Codegen error, got {err:?}"
        );
    }

    #[test]
    fn nb43_instance_value_header_carries_nominal_tag_and_panic_bit() {
        let tid = TypeDefId::new(7);
        let normal = rodata::instance_value_header(tid, false);
        let panic = rodata::instance_value_header(tid, true);
        assert_eq!(normal & bex2_abi::PANIC_BIT, 0);
        assert_eq!(panic & bex2_abi::PANIC_BIT, bex2_abi::PANIC_BIT);
        assert_eq!(panic & !bex2_abi::PANIC_BIT, normal);
        assert_ne!(normal, bex2_heap_types::TAG_TRUNC_CLASS.raw());
    }

    #[test]
    fn nb06_large_class_literal_uses_barriered_atomic_stores() {
        // 520 fields => `alloc_size = 32 + 520 * 16 = 8352 > LARGE_OBJECT_THRESHOLD (8192)`.
        let class_id = TypeDefId::new(0);
        let fields: Vec<LocalClassField> = (0..520)
            .map(|i| LocalClassField {
                name: Name::new(format!("f{i}")),
                ty: RuntimeTy::Int,
                template: TyTemplate::Int,
                description: None,
                alias: None,
                docstring: None,
                skip: false,
                stream_done: false,
                must_exist: true,
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                redact: false,
            })
            .collect();
        let class_td = LocalTypeDef {
            name: Name::new("Wide"),
            namespace: Vec::new(),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields,
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 0,
                methods: Vec::new(),
                cleanup: None,
            }),
        };

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Aggregate {
                    kind: AggregateKind::Class {
                        class: class_id,
                        type_arg_templates: Vec::new(),
                        finalizable: false,
                    },
                    fields: vec![Operand::Constant(Constant::Int(1)); 520],
                },
            },
            span: None,
        });
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(0))),
            },
            span: None,
        });
        bb0.terminator = Some(Terminator::Return);

        let mut program = minimal_int_program(0);
        program.type_defs.push((PackageIdx::new(0), class_td));
        program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![bb0],
            entry: BlockId(0),
            locals: vec![
                LocalDecl {
                    name: None,
                    ty: RuntimeTy::Int,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
                LocalDecl {
                    name: Some(Name::new("w")),
                    ty: RuntimeTy::Class(class_id, Box::new([])),
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
            ],
            captures: Vec::new(),
        });

        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            emit_clif: true,
            ..CompileOptions::default()
        };
        let obj = compile(&program, &roots, None, &TargetTriple::host(), &opts).expect("compile");
        let clif = obj.clif.as_deref().expect("CLIF emitted");
        let main_fn = clif
            .split("function ")
            .find(|chunk| chunk.contains(" tail {"))
            .expect("main tail fn");
        // Oversized class literal must initialize every slot with barriered `atomic_store`
        // (and card-table shift/mark), never unbarriered `store_fresh_nursery_slot`.
        assert!(
            main_fn.contains("atomic_store notrap aligned relaxed"),
            "expected barriered atomic_store for oversized LOS class literal:\nfunction {main_fn}"
        );
    }

    #[test]
    fn nb71_unmapped_bep092_builtin_returns_compile_error() {
        use baml_base::RustDirectives;
        use baml_bcu::mir::RustFnMeta;

        // Construct a BEP-092 `rust function` whose `FuncKey` is `InterfaceDefault`
        // (unsupported by `resolve_bep092_rust_fn_spec`), called from `main`.
        let iface_id = TypeDefId::new(0);
        let bad_rust_fid = FuncId::new(1);

        let bad_rust_func = LocalFunc {
            key: FuncKey::InterfaceDefault {
                interface: iface_id,
                name: Name::new("weird_rust_default"),
            },
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind: baml_bcu::mir::BuiltinKind::Vm,
                    native_key__vm_only: None,
                    rust: Some(RustFnMeta {
                        crate_name: Some(Name::new("std_weird")),
                        directives: RustDirectives::default(),
                    }),
                },
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::Builtin,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(bad_rust_fid)),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        });
        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Return);

        let mut program = minimal_int_program(0);
        program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![LocalDecl {
                name: None,
                ty: RuntimeTy::Int,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
            captures: Vec::new(),
        });
        program.funcs.push((PackageIdx::new(0), bad_rust_func));

        let roots = CompileRoots::root_package(&program);
        let err = compile(
            &program,
            &roots,
            None,
            &TargetTriple::host(),
            &CompileOptions::default(),
        )
        .expect_err("expected typed CompileError for unmapped BEP-092 rust fn key");
        assert!(
            matches!(err, CompileError::UnsupportedMir(ref u) if u.construct == "Bep092RustCall"),
            "expected UnsupportedMir(Bep092RustCall), got {err:?}"
        );
    }

    #[test]
    fn nb25_direct_call_missing_type_arg_returns_compile_error() {
        // Generic callee `id<T>(x: unknown) -> bool` uses `LoadType(TypeArgRef(0))`
        // so its `type_arity == 1`. Calling it with `ntypeargs = 0` must fail at
        // compile time instead of silently passing `TypeKey::Unknown`.
        let callee_fid = FuncId::new(1);
        let mut callee_bb0 = BasicBlock::new(BlockId(0));
        callee_bb0.statements = vec![
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(2)),
                    value: Rvalue::LoadType {
                        template: TyTemplate::TypeArgRef(0),
                        scoped_ty: None,
                    },
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Bool(true))),
                },
                span: None,
            },
        ];
        callee_bb0.terminator = Some(Terminator::Return);

        let callee_func = LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new("id_generic"))),
            file: None,
            body: MirFunction {
                arity: 1,
                span: None,
                kind: MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: vec![callee_bb0],
                    entry: BlockId(0),
                    locals: vec![
                        LocalDecl {
                            name: None,
                            ty: RuntimeTy::Bool,
                            span: None,
                            scope_span: None,
                            is_captured: false,
                            maybe_omitted: false,
                            checked_unknown: false,
                        },
                        LocalDecl {
                            name: Some(Name::new("x")),
                            ty: RuntimeTy::Unknown,
                            span: None,
                            scope_span: None,
                            is_captured: false,
                            maybe_omitted: false,
                            checked_unknown: false,
                        },
                        LocalDecl {
                            name: Some(Name::new("t")),
                            ty: RuntimeTy::Type,
                            span: None,
                            scope_span: None,
                            is_captured: false,
                            maybe_omitted: false,
                            checked_unknown: false,
                        },
                    ],
                    captures: Vec::new(),
                }),
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(1),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(callee_fid)),
            args: vec![Operand::Constant(Constant::Int(1))],
            ntypeargs: 0, // Missing type arg!
            destination: Place::Local(Local(1)),
            target: BlockId(1),
            unwind: None,
        });
        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(0))),
            },
            span: None,
        });
        bb1.terminator = Some(Terminator::Return);

        let mut program = minimal_int_program(0);
        program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![
                LocalDecl {
                    name: None,
                    ty: RuntimeTy::Int,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
                LocalDecl {
                    name: None,
                    ty: RuntimeTy::Bool,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
            ],
            captures: Vec::new(),
        });
        program.funcs.push((PackageIdx::new(0), callee_func));

        let roots = CompileRoots::root_package(&program);
        let err = compile(
            &program,
            &roots,
            None,
            &TargetTriple::host(),
            &CompileOptions::default(),
        )
        .expect_err("missing type argument on direct call must fail at compile time");
        assert!(
            matches!(err, CompileError::UnsupportedMir(ref u) if u.construct == "DirectCallTypeArgs"),
            "expected UnsupportedMir(DirectCallTypeArgs), got {err:?}"
        );
    }

    /// `minimal_int_program` whose body first runs `op` (an inline op as a
    /// statement, a call op as `bb0`'s terminator) on `nargs` int arguments.
    fn heap_op_program(
        op: Result<baml_bcu::mir::InlineHeapOp, baml_bcu::mir::CallHeapOp>,
        nargs: usize,
    ) -> LinkedMirProgram {
        let args = vec![Operand::Constant(Constant::Int(0)); nargs];
        let ret = Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(Constant::Int(0))),
            },
            span: None,
        };
        let mut bb0 = BasicBlock::new(BlockId(0));
        let mut blocks = Vec::new();
        match op {
            Ok(op) => {
                bb0.statements.push(Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::Heap { op, args },
                    },
                    span: None,
                });
                bb0.statements.push(ret);
                bb0.terminator = Some(Terminator::Return);
                blocks.push(bb0);
            }
            Err(op) => {
                bb0.terminator = Some(Terminator::HeapCall {
                    op,
                    type_args: Vec::new(),
                    args,
                    destination: Place::Local(Local(1)),
                    target: BlockId(1),
                    unwind: None,
                });
                let mut bb1 = BasicBlock::new(BlockId(1));
                bb1.statements.push(ret);
                bb1.terminator = Some(Terminator::Return);
                blocks.extend([bb0, bb1]);
            }
        }
        let mut program = minimal_int_program(0);
        let MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind else {
            unreachable!("minimal_int_program has a bytecode body");
        };
        body.blocks = blocks;
        let local = body.locals[0].clone();
        body.locals.push(LocalDecl {
            ty: RuntimeTy::Unknown,
            ..local
        });
        program
    }

    /// The IR a JSON op's helper call reads, after its one argument: the
    /// defaults of its missing arguments and type argument, and its constants.
    fn json_default_operands(name: &str) -> Vec<&'static str> {
        let (zero, one, unknown_ty, int_zero) = (
            &["iconst.i64 0"][..],
            &["iconst.i64 1"][..],
            &["symbol_value.i64", "load.i64"][..],
            &["iconst.i64 0", "iconst.i64 2", "iconcat"][..],
        );
        let parts: &[&[&str]] = match name {
            "json_decode" => &[zero, unknown_ty],
            "json_stringify" => &[zero, int_zero, zero],
            "json_from" => &[zero, zero, zero],
            "json_to" => &[zero, unknown_ty, zero],
            "to_json_default" => &[zero, one],
            "from_json_structural_default" => &[zero, one, unknown_ty],
            _ => unreachable!("{name} is not a JSON op"),
        };
        parts.concat()
    }

    /// The instructions of the compiled BAML function between its boxed
    /// argument (`iconst`, `iconst`, `iconcat`) and the resumable loop's first
    /// `stack_addr`, as `opcode` (plus the immediate of an `iconst`).
    fn json_default_operand_ir(clif: &str) -> Vec<String> {
        let body = &clif[clif.find(" tail {").expect("BAML function")..];
        let block1 = &body[body.find("\nblock1:\n").expect("block1")..];
        block1
            .lines()
            .skip(5)
            .filter_map(|line| line.split_once(" = ").map(|(_, ins)| ins))
            .take_while(|ins| !ins.starts_with("stack_addr"))
            .map(|ins| {
                let mut words = ins.split_whitespace();
                let opcode = words.next().unwrap_or_default();
                match words.next() {
                    Some(imm) if opcode.starts_with("iconst") => format!("{opcode} {imm}"),
                    _ => opcode.to_owned(),
                }
            })
            .collect()
    }

    /// A heap op with fewer value arguments than its lowering reads is a
    /// compile error naming the first missing one; the JSON ops' trailing
    /// arguments and type argument default instead.
    #[test]
    fn heap_op_missing_arguments() {
        use baml_bcu::mir::{CallHeapOp, FallibleHeapOp, InlineHeapOp};

        let ops = InlineHeapOp::all()
            .map(|op| (op.name(), Ok(op)))
            .chain(CallHeapOp::all().map(|op| (op.name(), Err(op))));
        for (name, op) in ops {
            let json = matches!(
                op,
                Err(CallHeapOp::Fallible(
                    FallibleHeapOp::JsonDecode
                        | FallibleHeapOp::JsonStringify
                        | FallibleHeapOp::JsonFrom
                        | FallibleHeapOp::JsonTo
                        | FallibleHeapOp::ToJsonDefault
                        | FallibleHeapOp::FromJsonStructuralDefault
                ))
            );
            let (required, ok_with_none) = match name {
                "task_report"
                | "task_stack"
                | "cancel_token_new"
                | "sys_collect_garbage"
                | "call_host_value" => (0, true),
                _ if json => (1, false),
                _ => (
                    op.map_or_else(CallHeapOp::value_arity, InlineHeapOp::value_arity),
                    false,
                ),
            };
            let program = heap_op_program(op, 0);
            let roots = CompileRoots::root_package(&program);
            let result = compile(
                &program,
                &roots,
                None,
                &TargetTriple::host(),
                &CompileOptions::default(),
            );
            if ok_with_none {
                assert!(result.is_ok(), "{name}: {:?}", result.err());
                continue;
            }
            let err = result.expect_err(name);
            assert!(
                matches!(&err, CompileError::UnsupportedMir(u)
                    if u.construct == format!("HeapOp({name})")
                        && u.detail == "expected at least 1 argument(s), got 0"),
                "{name}: {err:?}"
            );
            if json {
                let program = heap_op_program(op, 1);
                let roots = CompileRoots::root_package(&program);
                let opts = CompileOptions {
                    emit_clif: true,
                    ..CompileOptions::default()
                };
                let obj = compile(&program, &roots, None, &TargetTriple::host(), &opts)
                    .unwrap_or_else(|e| panic!("{name}: {e:?}"));
                assert_eq!(
                    json_default_operand_ir(&obj.clif.expect("clif")),
                    json_default_operands(name),
                    "{name}"
                );
            }
            if required > 1 {
                let program = heap_op_program(op, required - 1);
                let roots = CompileRoots::root_package(&program);
                let err = compile(
                    &program,
                    &roots,
                    None,
                    &TargetTriple::host(),
                    &CompileOptions::default(),
                )
                .expect_err(name);
                let detail = format!(
                    "expected at least {required} argument(s), got {}",
                    required - 1
                );
                assert!(
                    matches!(&err, CompileError::UnsupportedMir(u) if u.detail == detail),
                    "{name}: {err:?}"
                );
            }
        }
    }

    #[test]
    fn nb46_generic_class_field_metadata_preserves_type_arg_ref() {
        let class_id = TypeDefId::new(0);
        let class_td = LocalTypeDef {
            name: Name::new("Envelope"),
            namespace: Vec::new(),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: vec![LocalClassField {
                    name: Name::new("item"),
                    // `field.ty` is erased `TypeVar` (which `runtime_ty_to_type_key` maps
                    // to `Unknown`), while `field.template` carries `TypeArgRef(0)`.
                    ty: RuntimeTy::Unknown,
                    template: TyTemplate::TypeArgRef(0),
                    description: None,
                    alias: None,
                    docstring: None,
                    skip: false,
                    stream_done: false,
                    must_exist: true,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                }],
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 1,
                methods: Vec::new(),
                cleanup: None,
            }),
        };

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: class_id,
                            type_arg_templates: vec![TyTemplate::Int],
                            finalizable: false,
                        },
                        fields: vec![Operand::Constant(Constant::Int(1))],
                    },
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(0))),
                },
                span: None,
            },
        ];
        bb0.terminator = Some(Terminator::Return);

        let mut program = minimal_int_program(0);
        program.type_defs.push((PackageIdx::new(0), class_td));
        program.funcs[0].1.body.kind = MirFunctionKind::Bytecode(MirFunctionBody {
            blocks: vec![bb0],
            entry: BlockId(0),
            locals: vec![
                LocalDecl {
                    name: None,
                    ty: RuntimeTy::Int,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
                LocalDecl {
                    name: None,
                    ty: RuntimeTy::Class(class_id, Box::new([RuntimeTy::Int])),
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                },
            ],
            captures: Vec::new(),
        });

        let roots = CompileRoots::root_package(&program);
        let reach = reach::analyze(&program, &roots);
        let plan = rodata::prepare_static_metadata(
            &program,
            &reach,
            &rustc_hash::FxHashMap::default(),
            &rustc_hash::FxHashMap::default(),
            &rustc_hash::FxHashMap::default(),
        );
        let meta: bex2_abi::StaticProgramMetadata =
            borsh::from_slice(&plan.meta_bytes).expect("decode StaticProgramMetadata");
        let env_cls = meta
            .classes
            .iter()
            .find(|c| c.name == "Envelope")
            .expect("Envelope class metadata");
        let item_ty = &meta.types[env_cls.fields[0].ty_idx as usize];
        assert_eq!(
            *item_ty,
            bex2_abi::StaticTypeDesc::TypeArgRef(0),
            "Envelope<T>.item must encode TypeArgRef(0), not Unknown"
        );
    }

    #[test]
    fn duplicate_display_name_packages_emit_distinct_rodata_symbols() {
        use baml_base::LangPackage;
        use baml_bcu::{
            LocalClassDecl, LocalEnumDecl, LocalEnumVariant, LocalTypeDecl, LocalTypeDef,
            TypeDefId, mir::ClassCrossing,
        };

        let make_class = |name: &str| LocalTypeDef {
            namespace: vec![Name::new("ns")],
            name: Name::new(name),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: vec![],
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Fields,
                media: None,
                rust_type__vm_only: None,
                rust: None,
                generic_param_count: 0,
                methods: vec![],
                cleanup: None,
            }),
        };
        let make_enum = |name: &str| LocalTypeDef {
            namespace: vec![Name::new("ns")],
            name: Name::new(name),
            decl: LocalTypeDecl::Enum(LocalEnumDecl {
                variants: vec![LocalEnumVariant {
                    name: Name::new("A"),
                    description: None,
                    alias: None,
                    docstring: None,
                    skip: false,
                    json_rename: None,
                }],
                description: None,
                alias: None,
                docstring: None,
            }),
        };

        // Start from `minimal_int_program`: pkg 0 is `shared_pkg` (digest 0x11),
        // add a second ordinary `shared_pkg` (digest 0x22) and language pkg `baml`.
        let mut program = minimal_int_program(0);
        let template_pkg = program.packages[0].clone();
        program.packages[0].display_name = Name::new("shared_pkg");
        program.packages[0].meta_digest = [0x11; 32];
        program.packages[0].type_def_range = 0..2;
        program.packages.push(LinkedPackage {
            idx: PackageIdx::new(1),
            display_name: Name::new("shared_pkg"),
            kind: PackageKind::Ordinary,
            meta_digest: [0x22; 32],
            type_def_range: 2..4,
            func_range: 1..1,
            ..template_pkg.clone()
        });
        program.packages.push(LinkedPackage {
            idx: PackageIdx::new(2),
            display_name: Name::new("baml"),
            kind: PackageKind::Language(LangPackage::Baml),
            meta_digest: [0x01; 32],
            type_def_range: 4..5,
            func_range: 1..1,
            ..template_pkg
        });
        program.type_defs = vec![
            (PackageIdx::new(0), make_class("Widget")),
            (PackageIdx::new(0), make_enum("Mode")),
            (PackageIdx::new(1), make_class("Widget")),
            (PackageIdx::new(1), make_enum("Mode")),
            (PackageIdx::new(2), make_class("BuiltinError")),
        ];

        // Reference all 5 types from `answer()` so reachability includes them in rodata.
        let MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind else {
            unreachable!();
        };
        let local0 = body.locals[0].clone();
        for (tid, is_enum) in [(0, false), (1, true), (2, false), (3, true), (4, false)] {
            let local_idx = body.locals.len();
            let td = TypeDefId::new(tid);
            body.locals.push(LocalDecl {
                ty: if is_enum {
                    RuntimeTy::Enum(td)
                } else {
                    RuntimeTy::Class(td, Box::new([]))
                },
                ..local0.clone()
            });
            let value = if is_enum {
                Rvalue::Use(Operand::Constant(Constant::EnumVariant {
                    enum_ref: td,
                    index: 0,
                }))
            } else {
                Rvalue::Aggregate {
                    kind: AggregateKind::Class {
                        class: td,
                        type_arg_templates: vec![],
                        finalizable: false,
                    },
                    fields: vec![],
                }
            };
            body.blocks[0].statements.insert(
                0,
                Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(local_idx)),
                        value,
                    },
                    span: None,
                },
            );
        }

        let roots = CompileRoots::root_package(&program);
        let reach = reach::analyze(&program, &roots);
        let plan = rodata::prepare_static_metadata(
            &program,
            &reach,
            &rustc_hash::FxHashMap::default(),
            &rustc_hash::FxHashMap::default(),
            &rustc_hash::FxHashMap::default(),
        );

        assert_eq!(plan.class_symbols.len(), 3);
        assert_eq!(plan.enum_symbols.len(), 2);
        assert_ne!(plan.class_symbols[0], plan.class_symbols[1]);
        assert_ne!(plan.enum_symbols[0], plan.enum_symbols[1]);
        assert!(plan.class_symbols[0].contains("h1111111111111111"));
        assert!(plan.class_symbols[1].contains("h2222222222222222"));
        assert!(plan.class_symbols[2].starts_with("__baml_class_4_baml_"));
        assert!(!plan.class_symbols[0].contains("shared_pkg"));
        assert!(!plan.class_symbols[1].contains("shared_pkg"));

        let opts = CompileOptions {
            opt_level: OptLevel::Zero,
            profile: RuntimeProfile::Release,
            emit_clif: false,
            emit_disassembly: false,
        };
        let compiled =
            compile(&program, &roots, None, &TargetTriple::host(), &opts).expect("compile ok");
        assert!(!compiled.object.is_empty());

        // Identical `.bmeta` digests across pure-BAML packages must still compile
        // without Cranelift `DuplicateDefinition` on descriptor `.bss` slots.
        program.packages[1].meta_digest = [0x11; 32];
        let compiled_same = compile(&program, &roots, None, &TargetTriple::host(), &opts)
            .expect("identical meta_digest pure-BAML packages compile without DuplicateDefinition");
        assert!(!compiled_same.object.is_empty());

        // Rust code in a third package that depends on neither copy does not
        // care that there are two. One that depends on both could not tell
        // them apart.
        let rust_pkg = PackageIdx::new(3);
        program.packages.push(LinkedPackage {
            idx: rust_pkg,
            display_name: Name::new("rusty"),
            kind: PackageKind::Ordinary,
            meta_digest: [0x33; 32],
            type_def_range: 5..6,
            ..program.packages[1].clone()
        });
        let mut rust_class = make_class("Handle");
        let LocalTypeDecl::Class(cls) = &mut rust_class.decl else {
            unreachable!();
        };
        cls.rust = Some(baml_bcu::RustClassMeta { crate_name: None });
        program.type_defs.push((rust_pkg, rust_class));
        let MirFunctionKind::Bytecode(body) = &mut program.funcs[0].1.body.kind else {
            unreachable!();
        };
        let handle = TypeDefId::new(5);
        let local_idx = body.locals.len();
        body.locals.push(LocalDecl {
            ty: RuntimeTy::Class(handle, Box::new([])),
            ..local0
        });
        body.blocks[0].statements.insert(
            0,
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(local_idx)),
                    value: Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: handle,
                            type_arg_templates: vec![],
                            finalizable: false,
                        },
                        fields: vec![],
                    },
                },
                span: None,
            },
        );
        let edge = |target| baml_mir_linker::PackageEdge {
            name: Name::new(format!("dep{target}")),
            target: PackageIdx::new(target),
        };
        for (edges, ok) in [
            (vec![], true),
            (vec![edge(1)], true),
            (vec![edge(0), edge(1)], false),
        ] {
            let count = edges.len();
            program.packages[3].edges = edges;
            let result = compile(&program, &roots, None, &TargetTriple::host(), &opts);
            match result {
                Ok(_) => assert!(ok, "Rust code that sees both copies must be rejected"),
                Err(err) => {
                    assert!(!ok, "{count} edges: {err}");
                    assert!(
                        err.to_string()
                            .contains("duplicate native descriptor symbol")
                    );
                }
            }
        }
    }
}

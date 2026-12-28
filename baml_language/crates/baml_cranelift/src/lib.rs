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
mod lower;
mod rodata;
pub mod scion_module;
mod symbols;
mod trampoline;

use baml_bcu::mir::OptLevel;
use baml_mir_linker::LinkedMirProgram;
pub use baml_native_plan::{
    CompileRoots, NeededRustCrate, PackMode, PackTargetSpec, RuntimeProfile, UnsupportedMir,
    reach::reaches_runtime_compile,
    scion_plan::{DynamicPackagePlan, ScionDepOrigin},
};
pub(crate) use baml_native_plan::{heap_ops, reach};

/// Target triple string (e.g. `aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TargetTriple(pub String);

impl TargetTriple {
    /// Returns the host machine's target triple.
    pub fn host() -> Self {
        Self(target_lexicon::Triple::host().to_string())
    }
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
    /// `true` iff any reachable stdlib `rust "<crate>"` function requires an async I/O
    /// stdlib crate (`std_fs`, `std_net`, `std_process`, `std_http`, or `std_ws`).
    pub needs_io_runtime: bool,
    /// `true` iff the program can reach `reflect.Package.compile` and therefore
    /// embeds `PackageInterface` surfaces and requires linking `libbaml_native_compiler.a`.
    pub reaches_runtime_compile: bool,
    /// Sorted set of stdlib BEP-092 `rust "<crate>"` crate names referenced by
    /// reachable stdlib `rust function`s.
    pub needed_rust_crates: std::collections::BTreeSet<String>,
    /// Sorted list of all reachable BEP-092 `rust "<crate>"` targets (stdlib and user)
    /// carrying package provenance.
    pub needed_rust_crate_targets: Vec<NeededRustCrate>,
    /// Optional concatenated CLIF IR dump when [`CompileOptions::emit_clif`] is set.
    pub clif: Option<String>,
    /// Optional concatenated disassembly when [`CompileOptions::emit_disassembly`] is set.
    pub disassembly: Option<String>,
}

impl NativeObject {
    /// Returns all reachable non-stdlib (user/dependency) BEP-092 Rust crate targets.
    pub fn needed_user_rust_crates(&self) -> Vec<&NeededRustCrate> {
        self.needed_rust_crate_targets
            .iter()
            .filter(|c| !c.is_stdlib)
            .collect()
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

/// Fast reachability query returning all non-stdlib (user/dependency) BEP-092
/// Rust crate targets reachable from `roots`, without running Cranelift codegen.
pub fn reachable_user_rust_crates(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
) -> Vec<NeededRustCrate> {
    let seeded;
    let effective = if reach::reaches_runtime_compile(program, roots) {
        seeded = reach::seed_language_roots(program, roots);
        &seeded
    } else {
        roots
    };
    reach::analyze(program, effective)
        .needed_rust_crate_targets
        .into_iter()
        .filter(|c| !c.is_stdlib)
        .collect()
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

/// Compiles a dynamically-linked single package ([`DynamicPackagePlan`]) into a
/// relocatable native [`bex2_abi::Scion`] (`ArenaImage` + native machine code +
/// GC stack maps) ready to be grafted by `bex2_runtime::graft::graft_scion`.
pub fn compile_dynamic_scion(
    plan: &DynamicPackagePlan<'_>,
    surface_bytes: Vec<u8>,
    target: &TargetTriple,
    options: &CompileOptions,
) -> Result<bex2_abi::Scion, CompileError> {
    codegen::compile_dynamic_scion(plan, surface_bytes, target, *options)
}

/// Emits a standalone relocatable `.o` / `.obj` containing an exported
/// read-only NUL-terminated byte blob (`data_symbol`) and its 64-bit
/// little-endian length (`len_symbol`).
pub fn emit_rodata_blob_object(
    target: &TargetTriple,
    data_symbol: &str,
    len_symbol: &str,
    bytes: &[u8],
) -> Result<Vec<u8>, CompileError> {
    codegen::emit_rodata_blob_object(target, data_symbol, len_symbol, bytes)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use baml_base::Name;
    use baml_bcu::{
        FuncId, FuncKey, GlobalId, LocalClassDecl, LocalClassField, LocalFunc, LocalGlobal,
        LocalTypeDecl, LocalTypeDef, TypeDefId,
        mir::{
            AggregateKind, BasicBlock, BinOp, BlockId, BoundFrame, CellId, Constant, Local,
            MirFunction, MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeTy, Rvalue,
            StatementKind, Terminator, TyTemplate,
        },
    };
    use baml_mir_linker::{
        LinkedMirProgram, LinkedPackage, PackageIdx, PackageKind,
        testing::{
            assign, assign_to, bin, block, body, boolean, branch, bytecode, call, captured,
            class_agg, class_decl, class_field, class_rt, copy, enumeration, field, free, goto,
            int, linked_program, load_type, local, named, new_class, ret, returns, stmt, tmp,
            type_def,
        },
    };
    use baml_type::CallLayout;
    use cranelift_codegen::{
        Context,
        control::ControlPlane,
        ir::{AbiParam, Function, InstBuilder, Signature, Type, UserFuncName, Value},
        isa::{self, OwnedTargetIsa, TargetIsa},
        settings::{self, Configurable},
    };
    use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
    use target_lexicon::Triple;

    use super::*;

    /// Every target the backend ships, with its default ISA flags.
    const SHIPPED_TARGETS: [&str; 3] = [
        "aarch64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
    ];

    /// `key` with no source file.
    fn unfiled(key: FuncKey, body: MirFunction) -> LocalFunc {
        LocalFunc {
            key,
            file: None,
            body,
        }
    }

    /// A class field that must be present.
    fn required(name: &str, ty: RuntimeTy, template: TyTemplate) -> LocalClassField {
        LocalClassField {
            must_exist: true,
            ..class_field(name, ty, template)
        }
    }

    /// Package `test_pkg` whose one function `answer()` runs `body`, plus
    /// `type_defs` and `funcs` appended after it but left outside the
    /// package's ranges.
    fn answer_program_with(
        body: MirFunctionBody,
        type_defs: Vec<LocalTypeDef>,
        funcs: Vec<LocalFunc>,
    ) -> LinkedMirProgram {
        let mut program = linked_program(
            "test_pkg",
            Vec::new(),
            Vec::new(),
            vec![unfiled(free("answer"), bytecode(0, body))],
        );
        let pkg = PackageIdx::new(0);
        program
            .type_defs
            .extend(type_defs.into_iter().map(|t| (pkg, t)));
        program.funcs.extend(funcs.into_iter().map(|f| (pkg, f)));
        program
    }

    /// `answer() -> int { return_value }`.
    fn minimal_int_program(return_value: i64) -> LinkedMirProgram {
        answer_program_with(
            returns(vec![tmp(RuntimeTy::Int)], Rvalue::Use(int(return_value))),
            Vec::new(),
            Vec::new(),
        )
    }

    /// `O2`, release profile.
    fn o2(emit_clif: bool, emit_disassembly: bool) -> CompileOptions {
        CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif,
            emit_disassembly,
        }
    }

    /// Default options plus CLIF text.
    fn with_clif() -> CompileOptions {
        CompileOptions {
            emit_clif: true,
            ..CompileOptions::default()
        }
    }

    /// Compiles the root package of `program` for `triple`.
    fn compile_for(
        program: &LinkedMirProgram,
        triple: &str,
        opts: CompileOptions,
    ) -> Result<NativeObject, CompileError> {
        let roots = CompileRoots::root_package(program);
        compile(
            program,
            &roots,
            None,
            &TargetTriple(triple.to_string()),
            &opts,
        )
    }

    /// Compiles the root package of `program` for the host.
    fn compile_host(
        program: &LinkedMirProgram,
        opts: CompileOptions,
    ) -> Result<NativeObject, CompileError> {
        compile_for(program, &TargetTriple::host().0, opts)
    }

    /// The first BAML (`tail` call conv) function of `clif`, without its
    /// leading `function `.
    fn tail_fn(clif: &str) -> &str {
        clif.split("function ")
            .find(|chunk| chunk.contains(" tail {"))
            .expect("BAML tail function in CLIF")
    }

    /// The lines of `clif` that store 128 bits atomically. Cranelift prints
    /// `atomic_store.i128` when the value comes from another block and
    /// elides `.i128` when it is defined in the same block.
    fn atomic_store_count(clif: &str) -> usize {
        clif.lines()
            .filter(|line| {
                let t = line.trim();
                t.starts_with("atomic_store ") || t.starts_with("atomic_store.i128 ")
            })
            .count()
    }

    /// The instruction words of an `AArch64` object or code buffer.
    fn arm64_words(bytes: &[u8]) -> Vec<u32> {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect()
    }

    /// `dmb ish`, `dmb ishst` and `dmb ishld` as encoded `AArch64` words.
    const DMB_ISH: u32 = 0xD503_3BBF;
    const DMB_ISHST: u32 = 0xD503_3ABF;
    const DMB_ISHLD: u32 = 0xD503_39BF;

    /// Whether `word` is a 64-bit signed-offset `ldp rt1, rt2, [rn, #0]`
    /// (top 17 bits `0xA940_0000`).
    fn is_ldp_zero(word: u32) -> bool {
        (word & 0xFFFF_8000) == 0xA940_0000
    }

    /// Whether `word` is a 64-bit signed-offset `stp rt1, rt2, [rn, #0]`
    /// (top 17 bits `0xA900_0000`).
    fn is_stp_zero(word: u32) -> bool {
        (word & 0xFFFF_8000) == 0xA900_0000
    }

    /// A bare (non-`sp`) `ldp ... ]` disassembly line.
    fn is_bare_ldp(line: &str) -> bool {
        let t = line.trim();
        t.starts_with("ldp ") && t.ends_with(']') && !t.contains("[sp")
    }

    /// A Cranelift ISA for `triple` with shared `flags` and ISA `isa_flags`.
    fn isa(triple: &str, flags: &[(&str, &str)], isa_flags: &[(&str, &str)]) -> OwnedTargetIsa {
        let mut flag_builder = settings::builder();
        for &(name, value) in flags {
            flag_builder.set(name, value).unwrap();
        }
        let mut isa_builder = isa::lookup(Triple::from_str(triple).unwrap()).unwrap();
        for &(name, value) in isa_flags {
            isa_builder.set(name, value).unwrap();
        }
        isa_builder
            .finish(settings::Flags::new(flag_builder))
            .unwrap()
    }

    /// A one-block CLIF function `u0:index` in `isa`'s default call conv
    /// that returns what `build` returns for its parameters.
    fn clif_fn(
        isa: &dyn TargetIsa,
        index: u32,
        params: &[Type],
        returns: &[Type],
        build: impl FnOnce(&mut FunctionBuilder<'_>, &[Value]) -> Vec<Value>,
    ) -> Function {
        let mut sig = Signature::new(isa.default_call_conv());
        sig.params.extend(params.iter().map(|&t| AbiParam::new(t)));
        sig.returns
            .extend(returns.iter().map(|&t| AbiParam::new(t)));
        let mut func = Function::with_name_signature(UserFuncName::user(0, index), sig);
        let mut fb_ctx = FunctionBuilderContext::new();
        let mut builder = FunctionBuilder::new(&mut func, &mut fb_ctx);
        let block = builder.create_block();
        builder.append_block_params_for_function_params(block);
        builder.switch_to_block(block);
        builder.seal_block(block);
        let params = builder.block_params(block).to_vec();
        let results = build(&mut builder, &params);
        builder.ins().return_(&results);
        builder.finalize(isa.frontend_config());
        func
    }

    /// The `VCode` text and machine code of `func` compiled for `isa`.
    fn vcode(isa: &dyn TargetIsa, func: Function) -> (String, Vec<u8>) {
        let mut ctx = Context::for_function(func);
        ctx.set_disasm(true);
        let compiled = ctx.compile(isa, &mut ControlPlane::default()).unwrap();
        let vcode = compiled.vcode.clone().expect("vcode emitted");
        (vcode, compiled.buffer.data().to_vec())
    }

    #[test]
    fn compiles_minimal_program_deterministically() {
        let program = minimal_int_program(42);
        let roots = CompileRoots::root_package(&program);
        assert_eq!(roots.funcs, vec![FuncId::new(0)]);

        let pack = PackMode::Single {
            func: FuncId::new(0),
            display_name: "answer".to_string(),
        };
        let target = TargetTriple::host();
        let opts = o2(true, true);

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
            let err = compile_for(&program, bad, CompileOptions::default())
                .expect_err("invalid or unsupported triple should error");
            assert!(
                matches!(err, CompileError::InvalidTarget { .. }),
                "expected InvalidTarget for {bad}, got {err:?}"
            );
        }

        // Also verify a pack target that is not a compile root is rejected cleanly.
        let bad_pack = PackMode::Single {
            func: FuncId::new(99),
            display_name: "oob".to_string(),
        };
        let err = compile(
            &program,
            &roots,
            Some(&bad_pack),
            &TargetTriple::host(),
            &CompileOptions::default(),
        )
        .expect_err("a pack target outside the roots should error");
        assert!(matches!(err, CompileError::Module(_)));
    }

    /// Builds `exercise_atomics()`: a field, a cell, a tuple slot and a global,
    /// each stored then loaded. With `publish`, the instance and the tuple
    /// are stored into globals first, so another thread may reach them.
    fn slots_program(publish: bool) -> LinkedMirProgram {
        let class_id = TypeDefId::new(0);
        let global_id = GlobalId::new(0);
        let published_box = GlobalId::new(1);
        let published_pair = GlobalId::new(2);
        let cell = || Place::Deref(CellId::Local(Local(2)));

        // Locals:
        // _0: int (return value)
        // _1: Boxed (instance)
        // _2: int (captured cell)
        // _3: (int, int) (tuple)
        // _4: int (tuple index = 1)
        // _5.._8: int temporaries for reads & sums
        let mut locals = vec![
            tmp(RuntimeTy::Int),
            tmp(class_rt(class_id)),
            captured(tmp(RuntimeTy::Int)),
            tmp(RuntimeTy::Tuple(Box::new([RuntimeTy::Int, RuntimeTy::Int]))),
        ];
        locals.extend((4..=8).map(|_| tmp(RuntimeTy::Int)));

        let mut statements = vec![
            // 1. Allocate class instance (plain init writes), then atomic write & read field 0.
            assign(1, new_class(class_id, vec![int(10)])),
            assign_to(field(local(1), 0), Rvalue::Use(int(11))),
            assign(5, Rvalue::Use(Operand::Copy(field(local(1), 0)))),
            // 2. Allocate cell, then atomic write & read via Place::Deref.
            stmt(StatementKind::FreshCell {
                local: Local(2),
                carry_value: false,
            }),
            assign_to(cell(), Rvalue::Use(int(22))),
            assign(6, Rvalue::Use(Operand::Copy(cell()))),
            // 3. Allocate tuple (stack buffer uses plain stores), then atomic slot write & read.
            assign(
                3,
                Rvalue::Aggregate {
                    kind: AggregateKind::Tuple {
                        element_templates: Vec::new(),
                    },
                    fields: vec![int(1), int(2)],
                },
            ),
            assign_to(field(local(3), 1), Rvalue::Use(int(33))),
            assign(7, Rvalue::Use(Operand::Copy(field(local(3), 1)))),
            // 4. Atomic global store & load.
            stmt(StatementKind::StoreGlobal {
                global: global_id,
                value: int(44),
            }),
            assign(
                8,
                Rvalue::Use(Operand::Constant(Constant::GlobalItem(global_id))),
            ),
            // Sum all four reads into return local _0 so none are DCE'd.
            assign(5, bin(BinOp::Add, copy(5), copy(6))),
            assign(7, bin(BinOp::Add, copy(7), copy(8))),
            assign(0, bin(BinOp::Add, copy(5), copy(7))),
        ];
        if publish {
            let tuple_at = statements
                .iter()
                .position(|s| {
                    matches!(
                        &s.kind,
                        StatementKind::Assign {
                            destination: Place::Local(Local(3)),
                            ..
                        }
                    )
                })
                .expect("tuple allocation");
            statements.insert(
                tuple_at + 1,
                stmt(StatementKind::StoreGlobal {
                    global: published_pair,
                    value: copy(3),
                }),
            );
            statements.insert(
                1,
                stmt(StatementKind::StoreGlobal {
                    global: published_box,
                    value: copy(1),
                }),
            );
        }
        let global = |name: &str, ty: RuntimeTy| LocalGlobal {
            namespace: Vec::new(),
            name: Name::new(name),
            ty,
            span: None,
        };

        linked_program(
            "atomic_test_pkg",
            vec![type_def(
                "Boxed",
                LocalTypeDecl::Class(class_decl(vec![required(
                    "val",
                    RuntimeTy::Int,
                    TyTemplate::Int,
                )])),
            )],
            vec![
                global("G_COUNTER", RuntimeTy::Int),
                global("G_BOX", class_rt(class_id)),
                global(
                    "G_PAIR",
                    RuntimeTy::Tuple(Box::new([RuntimeTy::Int, RuntimeTy::Int])),
                ),
            ],
            vec![unfiled(
                free("exercise_atomics"),
                bytecode(
                    0,
                    body(locals, vec![block(0, statements, Terminator::Return)]),
                ),
            )],
        )
    }

    /// Apple Silicon default: relaxed `FEAT_LSE2` bare `ldp` and
    /// publication-safe `dmb ishst ; stp`, no `SeqCst` fences, no LL/SC.
    fn darwin_lse2_relaxed(triple: &str, disasm: &str) {
        assert!(
            disasm.contains("dmb ishst ; stp ") && disasm.lines().any(is_bare_ldp),
            "expected Apple Silicon relaxed FEAT_LSE2 bare `ldp` / `dmb ishst ; stp` in disassembly for {triple}\n{disasm}"
        );
        assert!(
            !disasm.contains("dmb ish ")
                && !disasm.contains("dmb ishld")
                && !disasm.contains("load_acquire_128")
                && !disasm.contains("store_release_128"),
            "Apple Silicon relaxed heap slots must emit zero SeqCst `dmb ish`/`dmb ishld` and zero LL/SC `ldaxp`/`stxp` for {triple}\n{disasm}"
        );
    }

    /// NB-73: `x86_64` without AVX uses portable `cmpxchg16b`, never `vmovdqa`.
    fn x64_portable(triple: &str, disasm: &str) {
        assert!(
            disasm.contains("cmpxchg16b") && !disasm.contains("vmovdqa"),
            "expected portable x86_64 `cmpxchg16b` (no AVX `vmovdqa`) in disassembly for {triple}\n{disasm}"
        );
    }

    #[test]
    fn compiles_i128_atomics_across_all_three_targets_and_verifies_clif() {
        let program = slots_program(true);
        let opts = o2(true, true);
        let disasm_checks: [fn(&str, &str); 3] = [darwin_lse2_relaxed, x64_portable, x64_portable];

        for (triple, check_disasm) in SHIPPED_TARGETS.into_iter().zip(disasm_checks) {
            let native = compile_for(&program, triple, opts)
                .unwrap_or_else(|e| panic!("failed to compile i128 atomics for {triple}: {e}"));
            assert!(
                !native.object.is_empty(),
                "empty object emitted for {triple}"
            );

            // Inspect emitted CLIF: shared heap fields, cells, tuple slots, and globals
            // MUST use `atomic_load.i128` / `atomic_store` (128-bit), while stack slots MUST
            // stay plain non-atomic loads/stores.
            let clif = native.clif.as_deref().expect("CLIF emitted");
            let atomic_loads = clif.matches("atomic_load.i128").count();
            let atomic_stores = atomic_store_count(clif);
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
            check_disasm(
                triple,
                native.disassembly.as_deref().expect("disassembly emitted"),
            );
        }
    }

    /// `program` compiled for `triple`, as an executable when `executable`.
    fn compile_slots(
        program: &LinkedMirProgram,
        triple: &str,
        executable: bool,
        opts: CompileOptions,
    ) -> NativeObject {
        let roots = CompileRoots::root_package(program);
        let pack = PackMode::Single {
            func: roots.funcs[0],
            display_name: "exercise_atomics".to_string(),
        };
        compile(
            program,
            &roots,
            executable.then_some(&pack),
            &TargetTriple(triple.to_string()),
            &opts,
        )
        .unwrap_or_else(|e| panic!("failed to compile for {triple}: {e}"))
    }

    /// The count of 128-bit atomic loads and stores in the CLIF of `program`
    /// compiled for `triple`, as an executable when `executable`.
    fn atomic_counts(program: &LinkedMirProgram, triple: &str, executable: bool) -> (usize, usize) {
        let native = compile_slots(program, triple, executable, o2(true, false));
        let clif = native.clif.expect("CLIF emitted");
        let user_fn = clif
            .split("\nfunction ")
            .find(|f| f.contains("exercise_atomics"))
            .unwrap_or(&clif)
            .to_string();
        (
            user_fn.matches("atomic_load.i128").count(),
            atomic_store_count(&user_fn),
        )
    }

    #[test]
    fn thread_local_objects_use_plain_slots() {
        for triple in SHIPPED_TARGETS {
            let (shared_loads, shared_stores) = atomic_counts(&slots_program(true), triple, false);
            let (local_loads, local_stores) = atomic_counts(&slots_program(false), triple, false);
            // The field and the tuple slot of objects that never leave the
            // function go plain; the cell and the global stay atomic. The
            // shared program also has the two stores that publish them.
            assert_eq!(
                (shared_loads - local_loads, shared_stores - local_stores),
                (2, 4),
                "{triple}: shared {shared_loads}/{shared_stores}, local {local_loads}/{local_stores}"
            );
        }
    }

    #[test]
    fn a_single_threaded_executable_uses_no_atomic_slots() {
        for triple in SHIPPED_TARGETS {
            assert_eq!(
                atomic_counts(&slots_program(true), triple, true),
                (0, 0),
                "{triple}"
            );
        }
    }

    /// The runtime learns from `PackDispatch::flags` to run one task at a time.
    #[test]
    fn a_single_threaded_executable_tells_the_runtime() {
        use cranelift_object::object::{self, Object as _, ObjectSection as _, ObjectSymbol as _};

        let flags = |executable: bool| {
            let native = compile_slots(
                &slots_program(true),
                "x86_64-unknown-linux-gnu",
                executable,
                CompileOptions::default(),
            );
            let elf = object::read::elf::ElfFile64::<object::Endianness>::parse(&*native.object)
                .expect("ELF object");
            let symbol = elf
                .symbols()
                .find(|s| s.name() == Ok(bex2_abi::PACK_DISPATCH_SYMBOL))
                .expect("pack dispatch is exported");
            let section = elf
                .section_by_index(symbol.section_index().expect("defined"))
                .expect("section");
            let at = usize::try_from(symbol.address()).expect("small object")
                + std::mem::offset_of!(bex2_abi::PackDispatch, flags);
            let bytes = &section.data().expect("data")[at..at + 4];
            u32::from_le_bytes(bytes.try_into().expect("four bytes"))
        };
        assert_eq!(flags(true), bex2_abi::PACK_FLAG_SINGLE_THREADED);
        assert_eq!(flags(false), 0);
    }

    #[test]
    fn frame_local_strings_emit_consuming_concat_and_early_release() {
        use baml_bcu::mir::{BinOp, OperandKind, RuntimeTy, Rvalue, Terminator};
        use baml_mir_linker::testing::{
            assign, block, body, branch, bytecode, copy, free, goto, linked_program, named, stmt,
            string, tmp,
        };

        let make_prog = |publish: bool, returns_str: bool| {
            let str_add = Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::String,
                left: copy(2),
                right: string("chunk"),
            };
            let ret_ty = if returns_str {
                RuntimeTy::String
            } else {
                RuntimeTy::Int
            };
            let mut b3_stmts = Vec::new();
            if publish {
                b3_stmts.push(stmt(baml_bcu::mir::StatementKind::StoreGlobal {
                    global: GlobalId::new(0),
                    value: copy(2),
                }));
            }
            if returns_str {
                b3_stmts.push(assign(0, Rvalue::Use(copy(2))));
            } else {
                b3_stmts.push(assign(
                    0,
                    Rvalue::Heap {
                        op: baml_bcu::mir::InlineHeapOp::Pure(
                            baml_bcu::mir::PureHeapOp::StringByteLen,
                        ),
                        args: vec![copy(2)],
                    },
                ));
            }
            let globals = vec![LocalGlobal {
                namespace: Vec::new(),
                name: Name::new("G_STR"),
                ty: RuntimeTy::String,
                span: None,
            }];
            let main = unfiled(
                free("str_loop"),
                bytecode(
                    1,
                    body(
                        vec![
                            tmp(ret_ty),
                            named("cond", RuntimeTy::Bool),
                            named("s", RuntimeTy::String),
                        ],
                        vec![
                            block(0, vec![assign(2, Rvalue::Use(string("")))], goto(1)),
                            block(1, Vec::new(), branch(1, 2, 3)),
                            block(2, vec![assign(2, str_add)], goto(1)),
                            block(3, b3_stmts, Terminator::Return),
                        ],
                    ),
                ),
            );
            linked_program("str_escape_pkg", Vec::new(), globals, vec![main])
        };

        let called_symbols = |publish: bool, returns_str: bool| -> Vec<String> {
            use cranelift_object::object::{
                self, Object as _, ObjectSection as _, ObjectSymbol as _, RelocationTarget,
            };

            let program = make_prog(publish, returns_str);
            let roots = CompileRoots::root_package(&program);
            let native = compile(
                &program,
                &roots,
                None,
                &TargetTriple("x86_64-unknown-linux-gnu".to_string()),
                &o2(false, false),
            )
            .expect("compile succeeds");
            let elf = object::read::elf::ElfFile64::<object::Endianness>::parse(&*native.object)
                .expect("ELF object");
            let mut called = Vec::new();
            for section in elf.sections() {
                for (_, reloc) in section.relocations() {
                    if let RelocationTarget::Symbol(sym_idx) = reloc.target()
                        && let Ok(sym) = elf.symbol_by_index(sym_idx)
                        && let Ok(name) = sym.name()
                    {
                        called.push(name.to_owned());
                    }
                }
            }
            called
        };

        // 1. Frame-local string: emits both consuming concat and early release.
        let local_syms = called_symbols(false, false);
        assert!(
            local_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_concat_local"),
            "frame-local string loop should call baml_rt_string_concat_local: {local_syms:?}"
        );
        assert!(
            local_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_release_local"),
            "frame-local string should call baml_rt_string_release_local: {local_syms:?}"
        );

        // 2. Returned string: releases overwritten loop values, never releases final result.
        let ret_syms = called_symbols(false, true);
        assert!(
            ret_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_concat_local"),
            "returned string loop should still call baml_rt_string_concat_local: {ret_syms:?}"
        );
        assert!(
            !ret_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_release_local"),
            "returned string must not call baml_rt_string_release_local: {ret_syms:?}"
        );

        // 3. Global-escaped string: uses plain concat and no early release.
        let global_syms = called_symbols(true, false);
        assert!(
            !global_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_concat_local"),
            "escaped string must not call baml_rt_string_concat_local: {global_syms:?}"
        );
        assert!(
            global_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_concat"),
            "escaped string should call plain baml_rt_string_concat: {global_syms:?}"
        );
        assert!(
            !global_syms
                .iter()
                .any(|s| s == "__baml_anchor_baml_rt_string_release_local"),
            "escaped string must not call baml_rt_string_release_local: {global_syms:?}"
        );
    }

    /// `aarch64-apple-darwin`: >= 4 relaxed `FEAT_LSE2` loads and stores in
    /// both the disassembly and the encoded Mach-O words, no `SeqCst` fence.
    fn darwin_lse2_vcode_and_bytes(native: &NativeObject) {
        let disasm = native.disassembly.as_deref().expect("disassembly emitted");
        let lse2_relaxed_loads = disasm.lines().filter(|l| is_bare_ldp(l)).count();
        let lse2_pub_stores = disasm
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.starts_with("dmb ishst ; stp ") && t.ends_with(']')
            })
            .count();
        assert!(
            lse2_relaxed_loads >= 4,
            "expected >= 4 relaxed FEAT_LSE2 bare `ldp` loads on aarch64-apple-darwin, got {lse2_relaxed_loads}\n{disasm}"
        );
        assert!(
            lse2_pub_stores >= 4,
            "expected >= 4 publication-safe FEAT_LSE2 `dmb ishst ; stp` stores on aarch64-apple-darwin, got {lse2_pub_stores}\n{disasm}"
        );
        assert!(
            !disasm.contains("dmb ish ")
                && !disasm.contains("dmb ish\n")
                && !disasm.contains("dmb ishld")
                && !disasm.contains("load_acquire_128")
                && !disasm.contains("store_release_128"),
            "aarch64-apple-darwin relaxed heap slots must emit zero SeqCst `dmb ish`/`dmb ishld` and zero LL/SC 128-bit atomics\n{disasm}"
        );

        let words = arm64_words(&native.object);
        let encoded_lse2_relaxed_loads = words
            .windows(3)
            .filter(|w| {
                let rt1 = w[1] & 0x1F;
                let rn = (w[1] >> 5) & 0x1F;
                let rt2 = (w[1] >> 10) & 0x1F;
                is_ldp_zero(w[1])
                    && rt1 != rt2
                    && rn != 31
                    && w[0] != DMB_ISH
                    && w[2] != DMB_ISHLD
                    && w[2] != DMB_ISH
            })
            .count();
        let encoded_lse2_pub_stores = words
            .windows(3)
            .filter(|w| w[0] == DMB_ISHST && is_stp_zero(w[1]) && w[2] != DMB_ISH)
            .count();
        assert!(
            encoded_lse2_relaxed_loads >= 4,
            "expected >= 4 encoded bare `ldp rt1, rt2, [rn]` loads (no dmb ish/ishld) in Mach-O bytes, found {encoded_lse2_relaxed_loads}"
        );
        assert!(
            encoded_lse2_pub_stores >= 4,
            "expected >= 4 encoded `dmb ishst ; stp rt1, rt2, [rn]` stores (no trailing dmb ish) in Mach-O bytes, found {encoded_lse2_pub_stores}"
        );
    }

    /// `AArch64` without `FEAT_LSE2`: LL/SC `load_acquire_128` /
    /// `store_release_128` (`ldaxp`/`stxp`), no LSE2 `ldp`/`stp`.
    fn aarch64_llsc(native: &NativeObject) {
        let disasm = native.disassembly.as_deref().expect("disassembly emitted");
        assert!(
            disasm.contains("load_acquire_128") && disasm.contains("store_release_128"),
            "portable aarch64-unknown-linux-gnu must fall back to LL/SC `load_acquire_128`/`store_release_128`\n{disasm}"
        );
        assert!(
            !disasm.contains("dmb ish ; ldp ")
                && !disasm.contains("dmb ish ; stp ")
                && !disasm.contains("dmb ishst ; stp "),
            "portable aarch64-unknown-linux-gnu without LSE2 must not emit LSE2 `ldp`/`stp` atomics\n{disasm}"
        );
    }

    /// `x86_64` with AVX: relaxed VEX `vmovdqa` loads & stores, encoded in the
    /// ELF bytes, with zero `mfence`, `cmpxchg16b` or unaligned `vmovdqu`.
    fn x64_avx(native: &NativeObject) {
        let disasm = native.disassembly.as_deref().expect("disassembly emitted");
        let vmovdqa_count = disasm.matches("vmovdqa ").count();
        assert!(
            vmovdqa_count >= 8,
            "expected >= 8 VEX `vmovdqa` instructions (4 loads + 4 stores) on x86_64 +avx, got {vmovdqa_count}\n{disasm}"
        );
        assert!(
            disasm.contains("vmovq ")
                && disasm.contains("vpextrq ")
                && disasm.contains("vpunpcklqdq "),
            "expected VEX `vmovq`, `vpextrq`, `vpunpcklqdq` on x86_64 +avx\n{disasm}"
        );
        assert!(
            !disasm.contains("mfence"),
            "x86_64 +avx relaxed 128-bit atomic loads/stores must emit zero `mfence` (x86-TSO)\n{disasm}"
        );
        assert!(
            !disasm.contains("cmpxchg16b"),
            "x86_64 +avx 128-bit atomic load/store must emit zero `cmpxchg16b`\n{disasm}"
        );
        assert!(
            !disasm.contains("vmovdqu"),
            "x86_64 +avx 128-bit atomic load/store must use aligned `vmovdqa`, never `vmovdqu`\n{disasm}"
        );
        // VEX-encoded `vmovdqa` load (opcode 0x6F) and store (opcode 0x7F).
        let has_vex_vmovdqa = |opcode: u8| {
            native
                .object
                .windows(3)
                .any(|w| w[0] == 0xC5 && (w[1] & 0x7F) == 0x79 && w[2] == opcode)
                || native.object.windows(4).any(|w| {
                    w[0] == 0xC4 && (w[1] & 0x1F) == 0x01 && (w[2] & 0x7F) == 0x79 && w[3] == opcode
                })
        };
        assert!(
            has_vex_vmovdqa(0x6F) && has_vex_vmovdqa(0x7F),
            "expected VEX-encoded vmovdqa load (0x6F) and store (0x7F) bytes in x86_64 +avx object"
        );
    }

    /// `x86_64` without AVX: portable `cmpxchg16b`, no `vmovdqa`.
    fn x64_cmpxchg16b(native: &NativeObject) {
        x64_portable(
            "x86_64 without AVX",
            native.disassembly.as_deref().expect("disassembly emitted"),
        );
    }

    /// NB-73: what each target lowers 128-bit heap-slot atomics to, by
    /// default (portable regardless of the host CPU) and with explicit ISA
    /// flags.
    #[test]
    fn i128_atomic_lowering_per_target_and_isa_flags() {
        type Row = (
            &'static str,
            &'static str,
            &'static [(&'static str, &'static str)],
            fn(&NativeObject),
        );
        let rows: [Row; 6] = [
            (
                "darwin_default_lse2",
                "aarch64-apple-darwin",
                &[],
                darwin_lse2_vcode_and_bytes,
            ),
            (
                "linux_arm64_default_llsc",
                "aarch64-unknown-linux-gnu",
                &[],
                aarch64_llsc,
            ),
            (
                "linux_arm64_without_lse2_llsc",
                "aarch64-unknown-linux-gnu",
                &[("has_lse2", "false")],
                aarch64_llsc,
            ),
            (
                "x64_with_avx_vmovdqa",
                "x86_64-unknown-linux-gnu",
                &[("has_avx", "true")],
                x64_avx,
            ),
            (
                "x64_without_avx_cmpxchg16b",
                "x86_64-unknown-linux-gnu",
                &[("has_avx", "false")],
                x64_cmpxchg16b,
            ),
            (
                "x64_default_cmpxchg16b",
                "x86_64-unknown-linux-gnu",
                &[],
                x64_cmpxchg16b,
            ),
        ];
        let program = slots_program(true);
        let roots = CompileRoots::root_package(&program);
        for (name, triple, isa_flags, check) in rows {
            let native = codegen::compile_program_with_isa_overrides(
                &program,
                &roots,
                None,
                &TargetTriple(triple.to_string()),
                o2(false, true),
                isa_flags,
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            check(&native);
        }
    }

    #[test]
    fn verifies_seqcst_i128_atomics_without_relaxed_flag() {
        use cranelift_codegen::ir::{MemFlagsData, types};

        // Verify `MemFlagsData` `"relaxed"` text Display and `set_by_name` round-trip.
        let mut parsed = MemFlagsData::new();
        assert!(!parsed.relaxed());
        assert_eq!(parsed.set_by_name("relaxed"), Ok(true));
        assert!(parsed.relaxed());
        assert!(parsed.to_string().contains("relaxed"));

        let seqcst_fn = |isa: &dyn TargetIsa| {
            clif_fn(
                isa,
                0,
                &[types::I64; 3],
                &[types::I64; 2],
                |builder, params| {
                    let val = builder.ins().iconcat(params[1], params[2]);
                    // Non-relaxed `MemFlagsData::trusted()` MUST remain full SeqCst!
                    let flags = MemFlagsData::trusted();
                    assert!(!flags.relaxed());
                    builder.ins().atomic_store(flags, val, params[0]);
                    let loaded = builder.ins().atomic_load(types::I128, flags, params[0]);
                    let (out_lo, out_hi) = builder.ins().isplit(loaded);
                    vec![out_lo, out_hi]
                },
            )
        };
        let speed = [("opt_level", "speed")];

        // 1. AArch64 LSE2 non-relaxed -> `dmb ish ; stp ; dmb ish` and `dmb ish ; ldp ; dmb ishld`.
        let arm = isa("aarch64-apple-darwin", &speed, &[("has_lse2", "true")]);
        let (vcode_text, code) = vcode(arm.as_ref(), seqcst_fn(arm.as_ref()));
        assert!(
            vcode_text.contains("dmb ish ; ldp ")
                && vcode_text.contains(" ; dmb ishld")
                && vcode_text.contains("dmb ish ; stp ")
                && vcode_text.contains(" ; dmb ish"),
            "non-relaxed AArch64 LSE2 must emit full SeqCst fences\n{vcode_text}"
        );
        assert!(
            !vcode_text.contains("dmb ishst"),
            "non-relaxed AArch64 LSE2 must not weaken store to `dmb ishst`\n{vcode_text}"
        );
        let words = arm64_words(&code);
        assert!(
            words.windows(3).any(|w| {
                let rt1 = w[1] & 0x1F;
                let rt2 = (w[1] >> 10) & 0x1F;
                w[0] == DMB_ISH && is_ldp_zero(w[1]) && rt1 != rt2 && w[2] == DMB_ISHLD
            }),
            "expected encoded `dmb ish ; ldp ; dmb ishld` in SeqCst AArch64 LSE2 code"
        );
        assert!(
            words
                .windows(3)
                .any(|w| { w[0] == DMB_ISH && is_stp_zero(w[1]) && w[2] == DMB_ISH }),
            "expected encoded `dmb ish ; stp ; dmb ish` in SeqCst AArch64 LSE2 code"
        );

        // 2. x86_64 AVX non-relaxed -> VEX `vmovdqa` load & store WITH `mfence`.
        let x64 = isa(
            "x86_64-unknown-linux-gnu",
            &speed,
            &[("has_cmpxchg16b", "true"), ("has_avx", "true")],
        );
        let (vcode_text, _) = vcode(x64.as_ref(), seqcst_fn(x64.as_ref()));
        assert!(
            vcode_text.matches("vmovdqa ").count() >= 2 && vcode_text.contains("mfence"),
            "non-relaxed x86_64 AVX must emit `vmovdqa` + `mfence` (SeqCst)\n{vcode_text}"
        );
        assert!(
            !vcode_text.contains("cmpxchg16b"),
            "x86_64 AVX SeqCst load/store must not fall back to `cmpxchg16b`\n{vcode_text}"
        );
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
        use cranelift_codegen::ir::{AtomicRmwOp, MemFlagsData, types};

        /// The `VCode` before the `Atomic128XchgSeq` line and after it.
        fn around_atomic(vcode: &str) -> (&str, &str) {
            let atomic_pos = vcode
                .find("atomically {")
                .unwrap_or_else(|| panic!("expected Atomic128XchgSeq in vcode:\n{vcode}"));
            let after_line_start = vcode[atomic_pos..]
                .find('\n')
                .map_or(vcode.len(), |n| atomic_pos + n);
            (&vcode[..atomic_pos], &vcode[after_line_start..])
        }

        let isa = isa(
            "x86_64-unknown-linux-gnu",
            &[
                ("opt_level", "speed"),
                ("enable_verifier", "true"),
                ("regalloc_checker", "true"),
            ],
            &[("has_cmpxchg16b", "true"), ("has_avx", "false")],
        );

        // Case 1: `atomic_store` of `iconcat(x, x)` where `x` is a single shared SSA vreg
        // (matching `Value::int(2)` = `[TAG_INT=2, 2]` after GVN); `x` stays live
        // across the store as the return value.
        let store = clif_fn(
            isa.as_ref(),
            0,
            &[types::I64, types::I64],
            &[types::I64],
            |builder, params| {
                let (addr, x) = (params[0], params[1]);
                let dup = builder.ins().iconcat(x, x);
                builder
                    .ins()
                    .atomic_store(MemFlagsData::trusted().with_relaxed(true), dup, addr);
                vec![x]
            },
        );
        let (vcode_text, _) = vcode(isa.as_ref(), store);
        let (before, after) = around_atomic(&vcode_text);
        assert!(
            before.contains("%rbx") && before.contains("%rcx"),
            "both %rbx and %rcx must be initialized BEFORE Atomic128XchgSeq:\n{vcode_text}"
        );
        assert!(
            !after.contains("movq %rcx, %rbx") && !after.contains("movq %rbx, %rcx"),
            "regalloc2 must NOT emit %rbx/%rcx copy AFTER Atomic128XchgSeq:\n{vcode_text}"
        );

        // Case 2: `atomic_rmw(Xchg)` of `iconcat(x, x)` where `addr` itself is also `x`
        // (self-referential store + live return value from `rax`/`rdx`), verified by `regalloc_checker`.
        let xchg = clif_fn(
            isa.as_ref(),
            1,
            &[types::I64],
            &[types::I64, types::I64],
            |builder, params| {
                let x = params[0];
                let dup = builder.ins().iconcat(x, x);
                let old = builder.ins().atomic_rmw(
                    types::I128,
                    MemFlagsData::trusted(),
                    AtomicRmwOp::Xchg,
                    x,
                    dup,
                );
                let (lo, hi) = builder.ins().isplit(old);
                vec![lo, hi]
            },
        );
        let (vcode_text, _) = vcode(isa.as_ref(), xchg);
        let (before, _) = around_atomic(&vcode_text);
        assert!(
            before.contains("%rbx") && before.contains("%rcx"),
            "both %rbx and %rcx must be initialized BEFORE Atomic128XchgSeq:\n{vcode_text}"
        );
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
        let capture = || Place::Deref(CellId::Capture(0));
        let cell = || Place::Deref(CellId::Local(Local(2)));
        let fresh_cell = |carry_value| {
            stmt(StatementKind::FreshCell {
                local: Local(2),
                carry_value,
            })
        };

        // Lambda 0: reads & writes `Place::Deref(CellId::Capture(0))` atomically.
        let lambda_fn = bytecode(
            0,
            MirFunctionBody {
                captures: vec![Some(RuntimeTy::Int)],
                ..body(
                    vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Int)],
                    vec![block(
                        0,
                        vec![
                            assign(1, Rvalue::Use(Operand::Copy(capture()))),
                            assign_to(capture(), Rvalue::Use(int(99))),
                            assign(0, Rvalue::Use(copy(1))),
                        ],
                        Terminator::Return,
                    )],
                )
            },
        );

        // Method `Boxed.get_val(self) -> int` (FuncId(1)): reads `self.val`.
        let method_func = unfiled(
            free("boxed_get_val"),
            bytecode(
                1,
                returns(
                    vec![tmp(RuntimeTy::Int), tmp(class_rt(class_id))],
                    Rvalue::Use(Operand::Copy(field(local(1), 0))),
                ),
            ),
        );

        // Main function (FuncId(0)):
        // _0: int (ret)
        // _1: Boxed
        // _2: int (captured cell)
        // _3: int (result of atomic field load kept live across safepoint calls!)
        // _4: Unknown (closure)
        // _5: Unknown (bound method)
        // _6: int (result of indirect CallValue on bound method)
        let bb0 = block(
            0,
            vec![
                assign(1, new_class(class_id, vec![int(7)])),
                // Atomic load of `_1.val` into `_3`; `_3` stays live across `FreshCell`,
                // `MakeClosure`, `MakeBoundMethod`, and `CallValue` safepoints!
                assign(3, Rvalue::Use(Operand::Copy(field(local(1), 0)))),
                // Allocate cell `_2`, write it, then `FreshCell { carry_value: true }`
                // (exercises `load_value_atomic` on `CellObject::value`!).
                fresh_cell(false),
                assign_to(cell(), Rvalue::Use(int(12))),
                fresh_cell(true),
                // Build closure referencing `lambda_idx = 0` so the lambda is reachable & lowered.
                assign(
                    4,
                    Rvalue::MakeClosure {
                        lambda_idx: 0,
                        captures: vec![copy(2)],
                        type_arg_templates: Vec::new(),
                    },
                ),
                // Build bound method on `_1` and invoke via `Terminator::CallValue`
                // (exercises `load_value_atomic` on `BoundMethodObject::receiver` in `lower_indirect_call`!).
                assign(
                    5,
                    Rvalue::MakeBoundMethod {
                        func: method_fid,
                        receiver: copy(1),
                        frame: BoundFrame::Receiver,
                    },
                ),
            ],
            Terminator::CallValue {
                has_trace: false,
                layout: CallLayout::positional(0),
                callee: copy(5),
                args: Vec::new(),
                destination: local(6),
                target: BlockId(1),
                unwind: None,
            },
        );
        let bb1 = block(
            1,
            vec![assign(0, bin(BinOp::Add, copy(3), copy(6)))],
            Terminator::Return,
        );
        let main_locals = vec![
            tmp(RuntimeTy::Int),
            tmp(class_rt(class_id)),
            captured(tmp(RuntimeTy::Int)),
            // Kept `Unknown` (boxed GC-tracked `I128`) so the test verifies
            // `atomic_load.i128` values live across safepoints enter `stack_map`.
            tmp(RuntimeTy::Unknown),
            tmp(RuntimeTy::Unknown),
            tmp(RuntimeTy::Unknown),
            tmp(RuntimeTy::Int),
        ];
        let main_func = unfiled(
            free("exercise_capture_bm_and_safepoint"),
            MirFunction {
                lambdas: vec![lambda_fn],
                ..bytecode(0, body(main_locals, vec![bb0, bb1]))
            },
        );

        let class_def = type_def(
            "Boxed",
            LocalTypeDecl::Class(LocalClassDecl {
                methods: vec![(Name::new("get_val"), method_fid)],
                ..class_decl(vec![required("val", RuntimeTy::Int, TyTemplate::Int)])
            }),
        );
        let program = linked_program(
            "capture_bm_pkg",
            vec![class_def],
            Vec::new(),
            vec![main_func, method_func],
        );
        let opts = o2(true, false);

        for triple in SHIPPED_TARGETS {
            let native = compile_for(&program, triple, opts)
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
            let atomic_stores = atomic_store_count(clif);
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
        let opts = o2(true, false);

        // 1. Call-free, loop-free leaf function must skip the prologue safepoint check.
        let leaf_obj = compile_host(&minimal_int_program(7), opts).expect("compile leaf");
        let leaf_tail_fn = tail_fn(leaf_obj.clif.as_deref().expect("CLIF emitted"));
        assert!(
            !leaf_tail_fn.contains("get_frame_pointer") && !leaf_tail_fn.contains("call fn"),
            "tiny call-free, loop-free leaf should skip safepoint poll:\nfunction {leaf_tail_fn}"
        );

        // 2. Loop function must emit BOTH prologue (`get_frame_pointer` + `ult`,
        //    calling `baml_rt_safepoint_or_overflow`) and backedge (`slt ..., 0`,
        //    calling `baml_rt_safepoint_poll`).
        let loop_body = body(
            vec![named("i", RuntimeTy::Int), named("cond", RuntimeTy::Bool)],
            vec![
                block(0, vec![assign(0, Rvalue::Use(int(0)))], goto(1)),
                block(
                    1,
                    vec![assign(1, bin(BinOp::Lt, copy(0), int(100)))],
                    branch(1, 2, 3),
                ),
                block(
                    2,
                    vec![assign(0, bin(BinOp::Add, copy(0), int(1)))],
                    goto(1),
                ),
                ret(3),
            ],
        );
        let loop_obj = compile_host(
            &answer_program_with(loop_body, Vec::new(), Vec::new()),
            opts,
        )
        .expect("compile tight_loop");
        let loop_tail_fn = tail_fn(loop_obj.clif.as_deref().expect("CLIF emitted"));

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
        for symbol in ["baml_rt_safepoint_or_overflow", "baml_rt_safepoint_poll"] {
            assert!(
                loop_obj
                    .object
                    .windows(symbol.len())
                    .any(|w| w == symbol.as_bytes()),
                "expected `{symbol}` symbol in compiled object"
            );
        }
    }

    /// The runtime-call stubs of a minimal program: NB-17 anchor stubs trap
    /// when unanchored and bump `rust_depth` around the call; NB-79 C-ABI
    /// `bool` returns are zero-extended.
    #[test]
    fn nb17_nb79_runtime_call_stubs() {
        let obj = compile_host(&minimal_int_program(1), with_clif()).expect("compile");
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

        // `baml_rt_safepoint_or_overflow` returns `bool` (`i8 uext`).
        assert!(
            clif.contains("-> i8 uext"),
            "expected C-ABI bool return signatures to carry `i8 uext` in CLIF:\n{clif}"
        );
    }

    /// The compile error of `answer()` running `blocks` (one `int` local)
    /// next to `funcs`.
    fn answer_compile_error(blocks: Vec<BasicBlock>, funcs: Vec<LocalFunc>) -> CompileError {
        let program =
            answer_program_with(body(vec![tmp(RuntimeTy::Int)], blocks), Vec::new(), funcs);
        compile_host(&program, CompileOptions::default()).expect_err("expected a compile error")
    }

    #[test]
    fn nb37_unwind_handler_without_landing_returns_compile_error() {
        let mut bb0 = block(0, Vec::new(), Terminator::Throw { value: int(1) });
        bb0.unwind = Some(BlockId(1));
        // Deliberately omit `bb1.landing = Some(...)`!
        let err = answer_compile_error(vec![bb0, ret(1)], Vec::new());
        assert!(
            matches!(err, CompileError::UnsupportedMir(ref u) if u.construct == "UnwindHandler"),
            "expected UnsupportedMir(UnwindHandler), got {err:?}"
        );
    }

    #[test]
    fn nb80_tail_call_frame_invariant_rejects_stack_arg_tail_call() {
        use cranelift_codegen::{
            ir::{self, UserExternalName, types},
            isa::CallConv,
        };

        let isa = isa(
            &TargetTriple::host().0,
            &[
                ("preserve_frame_pointers", "true"),
                ("enable_pinned_reg", "true"),
            ],
            &[],
        );

        // Caller takes 0 args (`incoming_args_size == 0`), but `return_call`s
        // a callee with 8 I64 params (`tail_args_size > 0`), which violates
        // `fp + 16 == caller_sp`.
        let mut caller_sig = Signature::new(CallConv::Tail);
        caller_sig.returns.push(AbiParam::new(types::I64));

        let mut callee_sig = Signature::new(CallConv::Tail);
        callee_sig.params.extend([AbiParam::new(types::I64); 8]);
        callee_sig.returns.push(AbiParam::new(types::I64));

        let mut func = Function::with_name_signature(UserFuncName::user(0, 1), caller_sig);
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
        let fields = (0..520)
            .map(|i| required(&format!("f{i}"), RuntimeTy::Int, TyTemplate::Int))
            .collect();
        let wide = type_def("Wide", LocalTypeDecl::Class(class_decl(fields)));
        let main = body(
            vec![tmp(RuntimeTy::Int), named("w", class_rt(class_id))],
            vec![block(
                0,
                vec![
                    assign(1, new_class(class_id, vec![int(1); 520])),
                    assign(0, Rvalue::Use(int(0))),
                ],
                Terminator::Return,
            )],
        );
        let program = answer_program_with(main, vec![wide], Vec::new());

        let obj = compile_host(&program, with_clif()).expect("compile");
        let main_fn = tail_fn(obj.clif.as_deref().expect("CLIF emitted"));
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
        use baml_bcu::mir::{BuiltinKind, FunctionOrigin, RustFnMeta};

        // Construct a BEP-092 `rust function` whose `FuncKey` is `InterfaceDefault`
        // (unsupported by `resolve_bep092_rust_fn_spec`), called from `main`.
        let bad_rust_func = unfiled(
            FuncKey::InterfaceDefault {
                interface: TypeDefId::new(0),
                name: Name::new("weird_rust_default"),
            },
            MirFunction {
                kind: MirFunctionKind::Builtin {
                    kind: BuiltinKind::Vm,
                    native_key__vm_only: None,
                    rust: Some(RustFnMeta {
                        crate_name: Some(Name::new("std_weird")),
                        directives: RustDirectives::default(),
                    }),
                },
                origin: FunctionOrigin::Builtin,
                ..bytecode(0, body(Vec::new(), Vec::new()))
            },
        );
        let call_bad = block(0, Vec::new(), call(FuncId::new(1), Vec::new(), 0, 1));

        let err = answer_compile_error(vec![call_bad, ret(1)], vec![bad_rust_func]);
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
        let callee_func = unfiled(
            free("id_generic"),
            bytecode(
                1,
                body(
                    vec![
                        tmp(RuntimeTy::Bool),
                        named("x", RuntimeTy::Unknown),
                        named("t", RuntimeTy::Type),
                    ],
                    vec![block(
                        0,
                        vec![
                            assign(2, load_type(TyTemplate::TypeArgRef(0))),
                            assign(0, Rvalue::Use(boolean(true))),
                        ],
                        Terminator::Return,
                    )],
                ),
            ),
        );

        let main = body(
            vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Bool)],
            vec![
                // Missing type arg!
                block(0, Vec::new(), call(FuncId::new(1), vec![int(1)], 1, 1)),
                block(1, vec![assign(0, Rvalue::Use(int(0)))], Terminator::Return),
            ],
        );
        let program = answer_program_with(main, Vec::new(), vec![callee_func]);
        let err = compile_host(&program, CompileOptions::default())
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
        let args = vec![int(0); nargs];
        let ret_zero = || assign(0, Rvalue::Use(int(0)));
        let blocks = match op {
            Ok(op) => vec![block(
                0,
                vec![assign(1, Rvalue::Heap { op, args }), ret_zero()],
                Terminator::Return,
            )],
            Err(op) => vec![
                block(
                    0,
                    Vec::new(),
                    Terminator::HeapCall {
                        op,
                        type_args: Vec::new(),
                        args,
                        destination: local(1),
                        target: BlockId(1),
                        unwind: None,
                    },
                ),
                block(1, vec![ret_zero()], Terminator::Return),
            ],
        };
        answer_program_with(
            body(vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Unknown)], blocks),
            Vec::new(),
            Vec::new(),
        )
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
                "cancel_token_new"
                | "task_id_current"
                | "os_thread_main"
                | "sys_collect_garbage"
                | "call_host_value" => (0, true),
                _ if json => (1, false),
                _ => (
                    op.map_or_else(CallHeapOp::value_arity, InlineHeapOp::value_arity),
                    false,
                ),
            };
            let result = compile_host(&heap_op_program(op, 0), CompileOptions::default());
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
                let obj = compile_host(&heap_op_program(op, 1), with_clif())
                    .unwrap_or_else(|e| panic!("{name}: {e:?}"));
                assert_eq!(
                    json_default_operand_ir(&obj.clif.expect("clif")),
                    json_default_operands(name),
                    "{name}"
                );
            }
            if required > 1 {
                let err = compile_host(
                    &heap_op_program(op, required - 1),
                    CompileOptions::default(),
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
        // `field.ty` is erased `TypeVar` (which `runtime_ty_to_type_key` maps
        // to `Unknown`), while `field.template` carries `TypeArgRef(0)`.
        let envelope = type_def(
            "Envelope",
            LocalTypeDecl::Class(LocalClassDecl {
                generic_param_count: 1,
                ..class_decl(vec![required(
                    "item",
                    RuntimeTy::Unknown,
                    TyTemplate::TypeArgRef(0),
                )])
            }),
        );
        let main = body(
            vec![
                tmp(RuntimeTy::Int),
                tmp(RuntimeTy::Class(class_id, Box::new([RuntimeTy::Int]))),
            ],
            vec![block(
                0,
                vec![
                    assign(
                        1,
                        class_agg(class_id, vec![TyTemplate::Int], false, vec![int(1)]),
                    ),
                    assign(0, Rvalue::Use(int(0))),
                ],
                Terminator::Return,
            )],
        );
        let program = answer_program_with(main, vec![envelope], Vec::new());

        let roots = CompileRoots::root_package(&program);
        let reach = reach::analyze(&program, &roots);
        let plan: rodata::StaticMetadataPlan = rodata::prepare_static_metadata(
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

        let in_ns = |name: &str, decl: LocalTypeDecl| LocalTypeDef {
            namespace: vec![Name::new("ns")],
            ..type_def(name, decl)
        };
        let make_class = |name: &str| in_ns(name, LocalTypeDecl::Class(class_decl(Vec::new())));
        let make_enum = |name: &str| in_ns(name, enumeration(&["A"]));

        // Start from `minimal_int_program`: pkg 0 is `shared_pkg` (digest 0x11),
        // add a second ordinary `shared_pkg` (digest 0x22) and language pkg `baml`.
        let mut program = minimal_int_program(0);
        let template_pkg = program.packages[0].clone();
        program.packages[0].display_name = Name::new("shared_pkg");
        program.packages[0].rust_digest = [0x11; 32];
        program.packages[0].type_def_range = 0..2;
        program.packages.push(LinkedPackage {
            idx: PackageIdx::new(1),
            display_name: Name::new("shared_pkg"),
            kind: PackageKind::Ordinary,
            rust_digest: [0x22; 32],
            type_def_range: 2..4,
            func_range: 1..1,
            ..template_pkg.clone()
        });
        program.packages.push(LinkedPackage {
            idx: PackageIdx::new(2),
            display_name: Name::new("baml"),
            kind: PackageKind::Language(LangPackage::Baml),
            rust_digest: [0x01; 32],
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
        let MirFunctionKind::Bytecode(main) = &mut program.funcs[0].1.body.kind else {
            unreachable!();
        };
        for (tid, is_enum) in [(0, false), (1, true), (2, false), (3, true), (4, false)] {
            let local_idx = main.locals.len();
            let td = TypeDefId::new(tid);
            let (ty, value) = if is_enum {
                (
                    RuntimeTy::Enum(td),
                    Rvalue::Use(Operand::Constant(Constant::EnumVariant {
                        enum_ref: td,
                        index: 0,
                    })),
                )
            } else {
                (class_rt(td), new_class(td, Vec::new()))
            };
            main.locals.push(tmp(ty));
            main.blocks[0]
                .statements
                .insert(0, assign(local_idx, value));
        }

        let roots = CompileRoots::root_package(&program);
        let reach = reach::analyze(&program, &roots);
        let plan: rodata::StaticMetadataPlan = rodata::prepare_static_metadata(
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
            ..CompileOptions::default()
        };
        let compiled =
            compile(&program, &roots, None, &TargetTriple::host(), &opts).expect("compile ok");
        assert!(!compiled.object.is_empty());

        // Identical digests across pure-BAML packages must still compile
        // without Cranelift `DuplicateDefinition` on descriptor `.bss` slots.
        program.packages[1].rust_digest = [0x11; 32];
        let compiled_same = compile(&program, &roots, None, &TargetTriple::host(), &opts)
            .expect("identical rust_digest pure-BAML packages compile without DuplicateDefinition");
        assert!(!compiled_same.object.is_empty());

        // Rust code in a third package that depends on neither copy does not
        // care that there are two. One that depends on both could not tell
        // them apart.
        let rust_pkg = PackageIdx::new(3);
        program.packages.push(LinkedPackage {
            idx: rust_pkg,
            display_name: Name::new("rusty"),
            kind: PackageKind::Ordinary,
            rust_digest: [0x33; 32],
            type_def_range: 5..6,
            ..program.packages[1].clone()
        });
        program.type_defs.push((
            rust_pkg,
            in_ns(
                "Handle",
                LocalTypeDecl::Class(LocalClassDecl {
                    rust: Some(baml_bcu::RustClassMeta { crate_name: None }),
                    ..class_decl(Vec::new())
                }),
            ),
        ));
        let MirFunctionKind::Bytecode(main) = &mut program.funcs[0].1.body.kind else {
            unreachable!();
        };
        let handle = TypeDefId::new(5);
        let local_idx = main.locals.len();
        main.locals.push(tmp(class_rt(handle)));
        main.blocks[0]
            .statements
            .insert(0, assign(local_idx, new_class(handle, Vec::new())));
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

        // A suffix tells them apart, so now it can depend on both.
        program.packages[1].symbol_suffix = Some("7f3a91c2".into());
        compile(&program, &roots, None, &TargetTriple::host(), &opts)
            .expect("packages with their own symbols compile");
    }

    #[test]
    fn elf_pic_objects_have_no_non_pic_relocations_or_readonly_relocs() {
        use cranelift_object::object::{
            self, Object, ObjectSection, RelocationFlags, SectionFlags,
        };

        let program = slots_program(true);
        let roots = CompileRoots::root_package(&program);
        let opts = CompileOptions {
            opt_level: OptLevel::Two,
            profile: RuntimeProfile::Release,
            emit_clif: false,
            emit_disassembly: false,
        };
        let pack = PackMode::Single {
            func: roots.funcs[0],
            display_name: "exercise_atomics".to_string(),
        };

        let emit_dir = std::env::var_os("BAML_SPIKE_EMIT_DIR").map(std::path::PathBuf::from);

        for triple in [
            "x86_64-unknown-linux-musl",
            "aarch64-unknown-linux-musl",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-apple-darwin",
        ] {
            for (mode_name, pack_opt) in [("lib", None), ("exe", Some(&pack))] {
                let native = compile(
                    &program,
                    &roots,
                    pack_opt,
                    &TargetTriple(triple.to_string()),
                    &opts,
                )
                .unwrap_or_else(|e| panic!("compile {triple} ({mode_name}) failed: {e}"));

                if let Some(dir) = &emit_dir {
                    std::fs::create_dir_all(dir).expect("create emit dir");
                    std::fs::write(
                        dir.join(format!("cranelift_{triple}_{mode_name}.o")),
                        &native.object,
                    )
                    .expect("write .o");
                }

                if triple.contains("linux") {
                    let parsed = object::File::parse(&*native.object).expect("parse ELF");
                    for section in parsed.sections() {
                        let name = section.name().unwrap_or("<unnamed>");
                        let is_writable = match section.flags() {
                            SectionFlags::Elf { sh_flags, .. } => {
                                (sh_flags & object::elf::SHF_WRITE) != object::elf::SectionFlags(0)
                            }
                            _ => false,
                        };
                        let is_exec = match section.flags() {
                            SectionFlags::Elf { sh_flags, .. } => {
                                (sh_flags & object::elf::SHF_EXECINSTR)
                                    != object::elf::SectionFlags(0)
                            }
                            _ => false,
                        };
                        for (_off, reloc) in section.relocations() {
                            if let RelocationFlags::Elf { r_type } = reloc.flags() {
                                // Check for non-PIC relocations in .text (e.g. R_X86_64_32, R_X86_64_32S).
                                if triple.starts_with("x86_64-") && is_exec {
                                    assert!(
                                        r_type != object::elf::R_X86_64_32
                                            && r_type != object::elf::R_X86_64_32S,
                                        "non-PIC x86_64 relocation r_type={r_type} in executable section {name} for {triple} ({mode_name})"
                                    );
                                }
                                // Check for absolute pointer relocations in non-writable sections (TEXTREL in -shared!).
                                if !is_writable && !is_exec && name.starts_with(".rodata") {
                                    assert!(
                                        r_type != object::elf::R_X86_64_64
                                            && r_type != object::elf::R_AARCH64_ABS64,
                                        "absolute relocation r_type={r_type} inside read-only section `{name}` for {triple} ({mode_name}) — breaks ld.lld -shared -z text!"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn emits_br_table_for_dense_switch_and_bsearch_for_sparse_switch() {
        use baml_bcu::mir::SwitchKey;

        let build_switch_program = |keys: &[i64]| -> LinkedMirProgram {
            let mut blocks = Vec::with_capacity(keys.len() + 2);
            let arms: Vec<(SwitchKey, BlockId)> = keys
                .iter()
                .enumerate()
                .map(|(i, &k)| (SwitchKey::Int(k), BlockId(i + 1)))
                .collect();
            let otherwise = BlockId(keys.len() + 1);
            blocks.push(BasicBlock {
                id: BlockId(0),
                statements: Vec::new(),
                terminator: Some(Terminator::Switch {
                    discriminant: Operand::copy_local(Local(1)),
                    arms,
                    otherwise,
                    exhaustive: false,
                    arm_names: Vec::new(),
                }),
                ..BasicBlock::new(BlockId(0))
            });
            for (i, &k) in keys.iter().enumerate() {
                let mut bb = BasicBlock::new(BlockId(i + 1));
                bb.statements.push(assign(0, Rvalue::Use(int(k * 10))));
                bb.terminator = Some(Terminator::Return);
                blocks.push(bb);
            }
            let mut def_bb = BasicBlock::new(otherwise);
            def_bb.statements.push(assign(0, Rvalue::Use(int(-1))));
            def_bb.terminator = Some(Terminator::Return);
            blocks.push(def_bb);

            let mir = MirFunctionBody {
                blocks,
                entry: BlockId(0),
                locals: vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Int)],
                captures: Vec::new(),
            };
            linked_program(
                "test_pkg",
                Vec::new(),
                Vec::new(),
                vec![unfiled(free("answer"), bytecode(1, mir))],
            )
        };

        let host = TargetTriple::host();
        let opts = o2(true, false);

        // Dense 8-arm switch (keys 10..=17) -> must emit Cranelift `br_table`.
        let dense = build_switch_program(&[10, 11, 12, 13, 14, 15, 16, 17]);
        let dense_obj = compile(
            &dense,
            &CompileRoots::root_package(&dense),
            None,
            &host,
            &opts,
        )
        .expect("dense switch compiles");
        let dense_clif = dense_obj.clif.as_deref().expect("emit_clif enabled");
        assert!(
            dense_clif.contains("br_table"),
            "expected dense 8-arm switch to emit `br_table`:\n{dense_clif}"
        );

        // Sparse 8-arm switch (keys spread across 1..100_000) -> binary search (`slt`), no `br_table`.
        let sparse = build_switch_program(&[1, 100, 1000, 5000, 10_000, 25_000, 50_000, 100_000]);
        let sparse_obj = compile(
            &sparse,
            &CompileRoots::root_package(&sparse),
            None,
            &host,
            &opts,
        )
        .expect("sparse switch compiles");
        let sparse_clif = sparse_obj.clif.as_deref().expect("emit_clif enabled");
        assert!(
            !sparse_clif.contains("br_table"),
            "sparse switch should not emit a huge br_table:\n{sparse_clif}"
        );
        assert!(
            sparse_clif.contains("icmp.i64 slt") || sparse_clif.contains("icmp slt"),
            "expected sparse 8-arm switch to emit binary search `slt`:\n{sparse_clif}"
        );
    }

    #[test]
    fn generic_arg_union_match_lowers_to_br_table_without_is_type() {
        // Class Id<T> { raw: int } + 6 node classes N0..N5.
        let id_tid = TypeDefId::new(0);
        let node_tids: Vec<TypeDefId> = (1..=6).map(TypeDefId::new).collect();

        let mut type_defs: Vec<LocalTypeDef> = Vec::new();
        type_defs.push(type_def(
            "Id",
            LocalTypeDecl::Class(LocalClassDecl {
                generic_param_count: 1,
                ..class_decl(vec![required("raw", RuntimeTy::Int, TyTemplate::Int)])
            }),
        ));
        for (i, _) in node_tids.iter().enumerate() {
            type_defs.push(type_def(
                &format!("N{i}"),
                LocalTypeDecl::Class(class_decl(Vec::new())),
            ));
        }

        // Build a 7-arm Rvalue::IsType + Terminator::Branch chain testing
        // Id<N0>..Id<N5> + Id<int>, falling through to an otherwise block.
        let mut arm_templates: Vec<TyTemplate> = node_tids
            .iter()
            .map(|&tid| TyTemplate::Class(tid, Box::new([])))
            .collect();
        arm_templates.push(TyTemplate::Int);

        let n_arms = arm_templates.len();
        let mut locals = vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Unknown)];
        let mut blocks = Vec::new();
        let first_body = n_arms;
        let otherwise = BlockId(n_arms * 2);

        for (i, arg_tmpl) in arm_templates.into_iter().enumerate() {
            let cond_local = Local(locals.len());
            locals.push(tmp(RuntimeTy::Bool));
            let else_bb = if i + 1 < n_arms {
                BlockId(i + 1)
            } else {
                otherwise
            };
            blocks.push(block(
                i,
                vec![assign(
                    cond_local.0,
                    Rvalue::IsType {
                        operand: Operand::copy_local(Local(1)),
                        test: baml_bcu::mir::TypeTest::Class {
                            class: id_tid,
                            args: vec![arg_tmpl],
                        },
                    },
                )],
                Terminator::Branch {
                    condition: Operand::copy_local(cond_local),
                    then_block: BlockId(first_body + i),
                    else_block: else_bb,
                },
            ));
        }

        for i in 0..n_arms {
            blocks.push(block(
                first_body + i,
                vec![assign(
                    0,
                    Rvalue::Use(int((i64::try_from(i).expect("arm idx fits i64") + 1) * 10)),
                )],
                Terminator::Return,
            ));
        }
        blocks.push(block(
            otherwise.0,
            vec![assign(0, Rvalue::Use(int(-1)))],
            Terminator::Return,
        ));

        let mir = MirFunctionBody {
            blocks,
            entry: BlockId(0),
            locals,
            captures: Vec::new(),
        };
        let program = linked_program(
            "generic_arg_jt_pkg",
            type_defs,
            Vec::new(),
            vec![unfiled(free("tag_of"), bytecode(1, mir))],
        );

        let host = TargetTriple::host();
        let opts = o2(true, false);
        let obj = compile(
            &program,
            &CompileRoots::root_package(&program),
            None,
            &host,
            &opts,
        )
        .expect("generic-arg union match compiles");
        let clif = obj.clif.as_deref().expect("emit_clif enabled");
        assert!(
            clif.contains("br_table"),
            "expected 7-arm Id<N0..N5|int> chain to emit `br_table`:\n{clif}"
        );
        // The hot dispatch path reads `TypeObject::canonical_id` and branches
        // directly into `br_table`; `baml_rt_is_type` only appears in the cold
        // `canonical_id == 0` fallback blocks emitted after `br_table`.
        let br_table_pos = clif.find("br_table").expect("br_table present");
        let hot_path = &clif[..br_table_pos];
        assert!(
            !hot_path.contains("baml_rt_is_type"),
            "expected hot path up to `br_table` to emit zero `baml_rt_is_type` calls:\n{hot_path}"
        );
    }

    #[test]
    fn unreachable_terminator_lowers_to_rt_trap_and_unwinds() {
        let mut bb0 = block(0, Vec::new(), Terminator::Unreachable);
        bb0.unwind = Some(BlockId(1));
        let mut bb1 = block(1, vec![assign(0, Rvalue::Use(int(7)))], Terminator::Return);
        bb1.landing = Some(baml_bcu::mir::Landing {
            error_local: Local(1),
            context_local: Local(2),
        });
        let program = answer_program_with(
            body(
                vec![
                    tmp(RuntimeTy::Int),
                    tmp(RuntimeTy::Unknown),
                    tmp(RuntimeTy::Unknown),
                ],
                vec![bb0, bb1],
            ),
            Vec::new(),
            Vec::new(),
        );

        let reachable = reach::analyze(&program, &CompileRoots::root_package(&program));
        assert!(
            reachable.funcs[0].can_throw,
            "a function containing Terminator::Unreachable must be marked `can_throw`"
        );

        let obj = compile_host(&program, with_clif()).expect("compile");
        let clif = obj.clif.as_deref().expect("CLIF emitted");
        let f = tail_fn(clif);
        assert!(
            !f.contains("trap user2"),
            "Terminator::Unreachable must raise a catchable panic instead of emitting `trap user2`:\nfunction {f}"
        );
        assert!(
            f.contains("call fn"),
            "Terminator::Unreachable must call the runtime trap helper:\nfunction {f}"
        );
    }

    #[test]
    fn unreachable_branch_not_entered_compiles_cleanly() {
        let bb0 = block(0, Vec::new(), branch(1, 1, 2));
        let bb1 = block(1, vec![assign(0, Rvalue::Use(int(42)))], Terminator::Return);
        let bb2 = block(2, Vec::new(), Terminator::Unreachable);
        let mir = body(
            vec![tmp(RuntimeTy::Int), tmp(RuntimeTy::Bool)],
            vec![bb0, bb1, bb2],
        );
        let program = linked_program(
            "test_pkg",
            Vec::new(),
            Vec::new(),
            vec![unfiled(free("answer"), bytecode(1, mir))],
        );

        for triple in SHIPPED_TARGETS {
            let obj = compile_for(&program, triple, o2(true, false))
                .unwrap_or_else(|e| panic!("compile for {triple} failed: {e:?}"));
            let clif = obj.clif.as_deref().expect("CLIF emitted");
            let f = tail_fn(clif);
            assert!(
                !f.contains("trap user2"),
                "Terminator::Unreachable fallback for {triple} must not emit `trap user2`:\nfunction {f}"
            );
            assert!(
                f.contains("iconst.i64 42"),
                "normal branch for {triple} should keep returning 42:\nfunction {f}"
            );
        }
    }

    #[test]
    fn keep_alive_roots_local_in_user_stack_map_at_o0_and_o2() {
        use baml_bcu::mir::IntrinsicOp;
        use cranelift_object::object::{self, Object, ObjectSection, ObjectSymbol};

        let make_program = |emit_keep_alive: bool| {
            let class_id = TypeDefId::new(0);
            let helper_id = FuncId::new(1);
            let mut bb1_stmts = Vec::new();
            if emit_keep_alive {
                bb1_stmts.push(stmt(StatementKind::Intrinsic {
                    op: IntrinsicOp::KeepAlive,
                    args: vec![copy(1)],
                }));
            }
            bb1_stmts.push(assign(0, Rvalue::Use(int(0))));

            let answer_mir = body(
                vec![
                    tmp(RuntimeTy::Int),
                    named("guard", class_rt(class_id)),
                    tmp(RuntimeTy::Int),
                ],
                vec![
                    block(
                        0,
                        vec![assign(1, new_class(class_id, Vec::new()))],
                        call(helper_id, Vec::new(), 2, 1),
                    ),
                    block(1, bb1_stmts, Terminator::Return),
                ],
            );
            let helper_mir = returns(vec![tmp(RuntimeTy::Int)], Rvalue::Use(int(0)));

            linked_program(
                "test_pkg",
                vec![type_def("Guard", LocalTypeDecl::Class(class_decl(vec![])))],
                Vec::new(),
                vec![
                    unfiled(free("answer"), bytecode(0, answer_mir)),
                    unfiled(free("helper"), bytecode(0, helper_mir)),
                ],
            )
        };

        let stack_map_func_count = |object_bytes: &[u8]| -> u64 {
            let file = object::File::parse(object_bytes).expect("parse object");
            let sym = file
                .symbols()
                .find(|s| {
                    s.name()
                        .is_ok_and(|n| n == "baml_stack_maps" || n == "_baml_stack_maps")
                })
                .expect("baml_stack_maps symbol present");
            let section = file
                .section_by_index(sym.section_index().expect("section"))
                .expect("section");
            let data = section.data().expect("section data");
            let off = usize::try_from(sym.address() - section.address())
                .expect("section offset fits usize");
            u64::from_le_bytes(data[off..off + 8].try_into().expect("u64 word"))
        };

        let with_ka = make_program(true);
        let without_ka = make_program(false);

        for triple in SHIPPED_TARGETS {
            for opt_level in [OptLevel::Zero, OptLevel::Two] {
                let opts = CompileOptions {
                    opt_level,
                    profile: RuntimeProfile::Release,
                    emit_clif: true,
                    emit_disassembly: false,
                };

                let obj_without = compile_for(&without_ka, triple, opts).unwrap_or_else(|e| {
                    panic!("compile without keep_alive ({triple}, {opt_level:?}): {e:?}")
                });
                assert_eq!(
                    stack_map_func_count(&obj_without.object),
                    0,
                    "without KeepAlive, dead class local should not appear in baml_stack_maps ({triple}, {opt_level:?})"
                );

                let obj_with = compile_for(&with_ka, triple, opts).unwrap_or_else(|e| {
                    panic!("compile with keep_alive ({triple}, {opt_level:?}): {e:?}")
                });
                let clif = obj_with.clif.as_deref().expect("CLIF emitted");
                let answer_clif = tail_fn(clif);
                assert!(
                    answer_clif.contains("stack_map=[") && answer_clif.contains("i128 @ ss"),
                    "KeepAlive must keep class local in call stack_map at ({triple}, {opt_level:?}):\nfunction {answer_clif}"
                );
                assert!(
                    stack_map_func_count(&obj_with.object) >= 1,
                    "KeepAlive must survive codegen into compiled.buffer.user_stack_maps() / baml_stack_maps at ({triple}, {opt_level:?})"
                );
            }
        }
    }
}

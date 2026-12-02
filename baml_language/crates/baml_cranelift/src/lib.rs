//! Clean-room, Salsa-free Cranelift AOT backend compiling
//! [`baml_mir_linker::LinkedMirProgram`] to relocatable native `.o` object
//! bytes in memory (Model B1 parallel Cranelift compilation).
//!
//! This crate is compile-only: it never spawns external linkers, never touches
//! the filesystem, and depends strictly on `baml_base`, `baml_type`, `baml_bcu`,
//! `baml_mir_linker`, and `baml_runtime_abi`.

mod codegen;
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
    /// Target triple the object was compiled for.
    pub target: TargetTriple,
    /// Total number of compiled functions emitted (BAML functions + lambdas + stubs).
    pub functions: usize,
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
        BcuMeta, FuncId, FuncKey, LocalFunc, PackageInterface,
        mir::{
            BasicBlock, BlockId, Constant, Local, LocalDecl, MirFunction, MirFunctionBody,
            MirFunctionKind, Operand, Place, RuntimeTy, Rvalue, Statement, StatementKind,
            Terminator,
        },
    };
    use baml_mir_linker::{LinkedMirProgram, LinkedPackage, PackageIdx, PackageKind};
    use baml_type::{CallLayout, WireName, wire::Digest};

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
                layout: CallLayout::positional(0),
                signature: None,
                origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                loop_form: None,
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
}

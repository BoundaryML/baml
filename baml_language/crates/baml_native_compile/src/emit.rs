//! Emitting a compiled package as a loadable wasm module, and the runtime's
//! compiler hook (`codegen` feature).
//!
//! [`emit_dynamic`] turns a [`CompiledPackage`] into a dynamic program module
//! for the ranges the runtime reserved. [`install_compiler_hooks`] installs
//! [`runtime_compile`] as `bex2_runtime`'s compiler, which runs the front
//! end, reserves ids and module ranges through the runtime, and emits.

use std::sync::{Mutex, PoisonError};

use baml_bcu::{GlobalId, TypeDefId};
use baml_mir_linker::PackageIdx;
use baml_native_plan::{CompileRoots, reloc::IdRelocation};
use baml_wasm::{CompileError, CompileOptions, DynamicSpec, ModuleBases, WasmObject};
use bex2_runtime::runtime_compile::{
    CompileDiagnostic, CompileJob, CompiledModule, CompilerHooks, IdPlacement, PackageArg,
};

use crate::{
    CompileRequest, CompiledPackage, DynamicPackage, HostImage, IdMap, PackageOrigin, PackageRef,
    RuntimeBases, compile,
};

/// Why a compiled package could not be emitted.
#[derive(Debug, thiserror::Error)]
pub enum EmitError {
    #[error(transparent)]
    IdMap(#[from] crate::IdMapError),
    #[error(transparent)]
    Compile(#[from] CompileError),
    #[error("the module's size changed between the sizing and the final emit")]
    Unstable,
    #[error("reservation failed: {0}")]
    Reserve(String),
}

/// The relocation of every id of `compiled.program` through `map`.
pub fn relocation(compiled: &CompiledPackage, map: &IdMap, type_index_base: u32) -> IdRelocation {
    let program = &compiled.program;
    IdRelocation {
        type_defs: (0..program.type_defs.len())
            .map(|i| map.type_def(TypeDefId::new(u32_of(i))).raw())
            .collect(),
        globals: (0..program.globals.len())
            .map(|i| map.global(GlobalId::new(u32_of(i))).raw())
            .collect(),
        packages: (0..program.packages.len())
            .map(|i| map.package(PackageIdx::new(u32_of(i))))
            .collect(),
        type_index_base,
    }
}

fn u32_of(v: usize) -> u32 {
    u32::try_from(v).expect("id fits in u32")
}

/// The roots of a dynamic module: every free function, type, and global of
/// the new package, so that reflection finds all of them.
pub fn dynamic_roots(compiled: &CompiledPackage) -> CompileRoots {
    CompileRoots::root_package(&compiled.program)
}

/// Emits `compiled` as a dynamic module. `new` is where the runtime placed
/// the new package's ids, `dynamic` the placements of the dynamic packages
/// it mounts, `bases` and `type_index_base` the module's reserved ranges.
///
/// # Errors
///
/// A missing placement, or an emitter error.
pub fn emit_dynamic(
    compiled: &CompiledPackage,
    dynamic: &[(u32, RuntimeBases)],
    new: RuntimeBases,
    bases: ModuleBases,
    type_index_base: u32,
    options: &CompileOptions,
) -> Result<WasmObject, EmitError> {
    let map = compiled.id_map(dynamic, new)?;
    let reloc = relocation(compiled, &map, type_index_base);
    let ids = compiled.new_ids();
    let spec = DynamicSpec {
        reloc,
        package: compiled.package,
        type_def_base: new.type_def_base,
        type_def_count: ids.type_defs.end - ids.type_defs.start,
        global_base: new.global_base,
        global_count: ids.globals.end - ids.globals.start,
    };
    let mut program = compiled.program.clone();
    // Host and mounted packages are already initialized.
    program.init_order = vec![compiled.package];
    let roots = dynamic_roots(compiled);
    Ok(baml_wasm::compile_dynamic(
        &program, &roots, bases, options, spec,
    )?)
}

/// Bases used to measure a module before its ranges are reserved. Data is
/// placed at a 64 KiB-aligned address so alignment padding matches any
/// 16-byte-aligned final base.
const SIZING_BASES: ModuleBases = ModuleBases {
    data_base: 0x0001_0000,
    table_base: 1,
    site_base: 1,
};

/// Ranges a dynamic module needs, measured by a sizing emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleSizes {
    pub data_len: u32,
    pub table_len: u32,
    pub site_count: u32,
    pub type_index_count: u32,
}

/// Emits `compiled` twice: once to measure the ranges it needs, then for the
/// ranges `place` returns. The two emits must agree on the sizes.
///
/// # Errors
///
/// As for [`emit_dynamic`], or [`EmitError::Unstable`].
pub fn emit_dynamic_placed(
    compiled: &CompiledPackage,
    dynamic: &[(u32, RuntimeBases)],
    new: RuntimeBases,
    options: &CompileOptions,
    place: impl FnOnce(ModuleSizes) -> Result<(ModuleBases, u32), String>,
) -> Result<(WasmObject, ModuleBases, u32), EmitError> {
    let sizing = emit_dynamic(compiled, dynamic, new, SIZING_BASES, 0, options)?;
    let sizes = ModuleSizes {
        data_len: sizing.data_len,
        table_len: sizing.table_len,
        site_count: sizing.site_count,
        type_index_count: sizing.static_type_count,
    };
    let (bases, type_index_base) = place(sizes).map_err(EmitError::Reserve)?;
    let object = emit_dynamic(compiled, dynamic, new, bases, type_index_base, options)?;
    if object.data_len != sizes.data_len
        || object.table_len != sizes.table_len
        || object.site_count != sizes.site_count
    {
        return Err(EmitError::Unstable);
    }
    Ok((object, bases, type_index_base))
}

/// The serialized compile surface of a loaded package.
pub fn surface_bytes(package: &DynamicPackage) -> Vec<u8> {
    borsh::to_vec(package).expect("a DynamicPackage serializes")
}

/// Decodes a compile surface written by [`surface_bytes`].
pub fn surface_from_bytes(bytes: &[u8]) -> Option<DynamicPackage> {
    borsh::from_slice(bytes).ok()
}

/// Decoded host images, by the address of their compressed bytes.
static IMAGES: Mutex<Vec<(usize, &'static HostImage)>> = Mutex::new(Vec::new());

fn host_image(bytes: &[u8]) -> Result<&'static HostImage, String> {
    let key = bytes.as_ptr() as usize;
    let mut images = IMAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, image)) = images.iter().find(|(k, _)| *k == key) {
        return Ok(image);
    }
    let image = HostImage::from_bytes(bytes).map_err(|e| e.to_string())?;
    let image: &'static HostImage = Box::leak(Box::new(image));
    images.push((key, image));
    Ok(image)
}

/// Installs [`runtime_compile`] as the runtime's compiler.
pub fn install_compiler_hooks() {
    bex2_runtime::runtime_compile::set_compiler_hooks(CompilerHooks {
        compile: runtime_compile,
    });
}

fn diag(code: &str, message: impl Into<String>) -> Vec<CompileDiagnostic> {
    vec![CompileDiagnostic {
        code: code.to_owned(),
        message: message.into(),
    }]
}

/// The runtime's compiler hook: compile, reserve, emit.
///
/// # Errors
///
/// The compile's error diagnostics, or one `E_RUNTIME_INTERNAL` diagnostic
/// for a failure after the front end.
pub fn runtime_compile(job: CompileJob<'_>) -> Result<CompiledModule, Vec<CompileDiagnostic>> {
    let image = host_image(job.host_image).map_err(|e| diag("E_RUNTIME_INTERNAL", e))?;
    let mut dynamic_packages = Vec::new();
    for (id, bytes) in &job.dynamic_packages {
        let Some(mut package) = surface_from_bytes(bytes) else {
            return Err(diag(
                "E_RUNTIME_INTERNAL",
                format!("dynamic package {id} has an unreadable surface"),
            ));
        };
        package.id = *id;
        dynamic_packages.push(package);
    }
    let request = CompileRequest {
        files: job.files,
        packages: job
            .packages
            .iter()
            .map(|(alias, arg)| {
                let r = match *arg {
                    PackageArg::Host(i) => PackageRef::Host(i),
                    PackageArg::Dynamic(id) => PackageRef::Dynamic(id),
                };
                (alias.clone(), r)
            })
            .collect(),
        dynamic_packages,
        display_name: None,
        opt: None,
    };
    let compiled = compile(image, request).map_err(|diags| {
        diags
            .into_iter()
            .filter(crate::Diagnostic::is_error)
            .map(|d| CompileDiagnostic {
                code: d.code,
                message: d.message,
            })
            .collect::<Vec<_>>()
    })?;
    let ids = compiled.new_ids();
    let reserve = job.reserve;
    let placed: IdPlacement = reserve
        .ids(
            ids.type_defs.end - ids.type_defs.start,
            ids.globals.end - ids.globals.start,
        )
        .map_err(|e| diag("E_RUNTIME_INTERNAL", e))?;
    let mut dynamic = Vec::new();
    for origin in &compiled.origins {
        if let PackageOrigin::Dynamic(id) = origin {
            let p = reserve.placement(*id).ok_or_else(|| {
                diag("E_RUNTIME_INTERNAL", format!("dynamic package {id} has no placement"))
            })?;
            dynamic.push((
                *id,
                RuntimeBases {
                    package: p.package,
                    type_def_base: p.type_def_base,
                    global_base: p.global_base,
                },
            ));
        }
    }
    let new = RuntimeBases {
        package: placed.package,
        type_def_base: placed.type_def_base,
        global_base: placed.global_base,
    };
    let mut module_placement = None;
    let (object, _, _) = emit_dynamic_placed(
        &compiled,
        &dynamic,
        new,
        &CompileOptions::default(),
        |sizes| {
            let m = reserve.module(
                sizes.data_len,
                sizes.table_len,
                sizes.site_count,
                sizes.type_index_count,
            )?;
            module_placement = Some(m);
            Ok((
                ModuleBases {
                    data_base: m.data_base,
                    table_base: m.table_base,
                    site_base: m.site_base,
                },
                m.type_index_base,
            ))
        },
    )
    .map_err(|e| diag("E_RUNTIME_INTERNAL", e.to_string()))?;
    let surface = surface_bytes(&compiled.to_dynamic_package(placed.package));
    Ok(CompiledModule {
        bytes: object.bytes,
        surface,
        ids: placed,
        module: module_placement.expect("emit_dynamic_placed reserved the module"),
    })
}

/// The symbol of the `reflect.Package._compile` native.
const COMPILE_NATIVE_SYMBOL: &str = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile";

/// Whether `program` can call `reflect.Package.compile`, so that a static
/// build of it must embed a host image.
pub fn needs_host_image(program: &baml_mir_linker::LinkedMirProgram, roots: &CompileRoots) -> bool {
    let reach = baml_native_plan::reach::analyze_with(
        program,
        roots,
        baml_native_plan::reach::ReachOptions {
            runtime_compile_natives: true,
        },
    );
    reach
        .bep092_rust_fns
        .iter()
        .any(|f| f.symbol_name == COMPILE_NATIVE_SYMBOL)
}

/// Builds the static program module for `world`: with an embedded compressed
/// host image when the program reaches `reflect.Package.compile`, without
/// one otherwise (the same output as [`baml_wasm::compile`]).
///
/// # Errors
///
/// The host image could not be built, or the emitter failed.
pub fn compile_static(
    world: &baml_db::CheckedWorld<'_>,
    program: &baml_mir_linker::LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&baml_wasm::PackMode>,
    bases: ModuleBases,
    options: &CompileOptions,
    opt: baml_bcu::mir::OptLevel,
) -> Result<WasmObject, String> {
    if !needs_host_image(program, roots) {
        return baml_wasm::compile(program, roots, pack, bases, options).map_err(|e| e.to_string());
    }
    let image = HostImage::build(world, opt)
        .and_then(|image| image.to_compressed_bytes())
        .map_err(|e| e.to_string())?;
    baml_wasm::compile_with_image(program, roots, pack, bases, options, image)
        .map_err(|e| e.to_string())
}

//! Model B1 parallel Cranelift codegen (`LinkedMirProgram -> NativeObject`).
//!
//! 1. Builds the target ISA with frame pointers preserved, inline probe stack,
//!    and raw return addresses (`sign_return_address = false` on Apple arm64).
//! 2. Pre-declares every function and `.rodata` symbol deterministically.
//! 3. Lowers & compiles all functions in parallel via `rayon` (longest-first
//!    scheduling, thread-local `Context` + `FunctionBuilderContext`).
//! 4. Feeds precompiled machine code + relocations into `ObjectModule`
//!    sequentially in deterministic `CraneliftFuncId` order, emits `baml_stack_maps`
//!    and `.rodata` descriptors, and returns bit-for-bit deterministic `.o` bytes.

use std::str::FromStr;

use baml_bcu::{LocalTypeDecl, mir::OptLevel};
use baml_mir_linker::{LinkedMirProgram, escape::ProgramEscape};
use baml_native_plan::{
    reach::{ReachOptions, reaches_runtime_compile, seed_language_roots},
    scion_plan::DynamicPackagePlan,
    threads::{ThreadModel, thread_model},
};
use bex2_abi::{STACK_MAP_VALUE, Scion, StackMapSite};
use cranelift_codegen::{
    CompiledCode, Context,
    control::ControlPlane,
    ir::{self, types},
    isa::{self, OwnedTargetIsa},
    settings::{self, Configurable},
};
use cranelift_frontend::FunctionBuilderContext;
use cranelift_module::{FuncId as CraneliftFuncId, Module, ModuleReloc, default_libcall_names};
use cranelift_object::{ObjectBuilder, ObjectModule};
use rayon::prelude::*;
use target_lexicon::{Architecture, Endianness, OperatingSystem, PointerWidth, Triple};

use crate::{
    CompileError, CompileOptions, CompileRoots, NativeObject, PackMode, TargetTriple,
    lower::{SharingAnalysis, lower_mir_function},
    reach::{self, CompiledFuncId, HookKind},
    rodata::{self, FuncStackMaps, instance_value_header},
    scion_module::ScionModule,
    symbols::{CompiledSymbols, RuntimeCallSpec},
    trampoline::{self, CleanupHeader, HookSelfKind, TrampolineKind},
};

/// What to build for a [`ScheduledJob`]'s `cl_func_id`.
enum CompileJob<'a> {
    MirFunc(CompiledFuncId),
    Trampoline(CompiledFuncId, TrampolineKind),
    AnchorStub(&'a RuntimeCallSpec),
    CleanupHook(CompiledFuncId, HookSelfKind, CleanupHeader),
    ProgramInit,
    ScionInit,
    CMain { rt_main: CraneliftFuncId },
}

struct ScheduledJob<'a> {
    cl_func_id: CraneliftFuncId,
    weight: usize,
    job: CompileJob<'a>,
}

struct CompiledUnit {
    cl_func_id: CraneliftFuncId,
    alignment: u64,
    bytes: Vec<u8>,
    relocs: Vec<ModuleReloc>,
    stack_maps: Vec<(u32, Vec<u32>)>,
    src_ranges: Vec<(u32, u32, u32)>,
    source_locs: Vec<crate::lower::MirSourceLoc>,
    clif: Option<String>,
    disasm: Option<String>,
}

/// Verifies the GC stack-walk invariant `fp + 2 * WORD_SIZE == caller_sp` using
/// Cranelift's actual compiled [`MachBufferFrameLayout`] (`NB-80`).
///
/// Cranelift preserves `fp + 16 == caller_sp` iff the prologue's incoming-arg
/// resize `tail_args_size - incoming_args_size` is zero. Whenever a `return_call`
/// requires more stack argument space than the caller's incoming argument area,
/// Cranelift shifts the saved `(FP, LR)` down by that difference, breaking our
/// GC stack walker.
pub(crate) fn verify_tail_call_frame_invariant(
    func: &ir::Function,
    compiled: &CompiledCode,
) -> Result<(), CompileError> {
    let layout = compiled
        .buffer
        .frame_layout()
        .expect("Cranelift populates MachBufferFrameLayout on every compiled function");
    let diff = layout
        .tail_args_size
        .saturating_sub(layout.incoming_args_size);
    if diff != 0 {
        return Err(CompileError::Codegen(format!(
            "NB-80 invariant violation: `{}` resized incoming args by {diff}B \
             (tail_args_size={} > incoming_args_size={}), breaking fp + 16 == caller_sp",
            func.name, layout.tail_args_size, layout.incoming_args_size
        )));
    }
    Ok(())
}

fn set_flag(builder: &mut impl Configurable, name: &str, value: &str) -> Result<(), CompileError> {
    builder
        .set(name, value)
        .map_err(|e| CompileError::Codegen(format!("failed to set {name}: {e}")))
}

/// Emits a standalone relocatable `.o` / `.obj` containing two exported
/// `.rodata` symbols:
/// - `data_symbol`: `bytes` followed by a trailing NUL byte (`align 8`),
/// - `len_symbol`: `bytes.len() as u64` in little-endian (`align 8`).
pub(crate) fn emit_rodata_blob_object(
    target: &TargetTriple,
    data_symbol: &str,
    len_symbol: &str,
    bytes: &[u8],
) -> Result<Vec<u8>, CompileError> {
    use cranelift_module::{DataDescription, Linkage};

    let isa = build_isa(target, CompileOptions::default(), true, &[])?;
    let obj_builder = ObjectBuilder::new(isa, "baml_rodata_blob", default_libcall_names())
        .map_err(|e| CompileError::Module(e.to_string()))?;
    let mut module = ObjectModule::new(obj_builder);

    let data_id = module.declare_data(data_symbol, Linkage::Export, false, false)?;
    let mut data_buf = Vec::with_capacity(bytes.len() + 1);
    data_buf.extend_from_slice(bytes);
    data_buf.push(0);
    let mut data_desc = DataDescription::new();
    data_desc.define(data_buf.into_boxed_slice());
    data_desc.set_align(8);
    module.define_data(data_id, &data_desc)?;

    let len_id = module.declare_data(len_symbol, Linkage::Export, false, false)?;
    let mut len_desc = DataDescription::new();
    len_desc.define(
        (bytes.len() as u64)
            .to_le_bytes()
            .to_vec()
            .into_boxed_slice(),
    );
    len_desc.set_align(8);
    module.define_data(len_id, &len_desc)?;

    module
        .finish()
        .emit()
        .map_err(|e| CompileError::Object(e.to_string()))
}

/// Builds the Cranelift [`OwnedTargetIsa`] for `target` and `options`.
fn build_isa(
    target: &TargetTriple,
    options: CompileOptions,
    is_pic: bool,
    isa_overrides: &[(&str, &str)],
) -> Result<OwnedTargetIsa, CompileError> {
    let triple = Triple::from_str(&target.0).map_err(|e| CompileError::InvalidTarget {
        triple: target.0.clone(),
        detail: e.to_string(),
    })?;

    if triple.pointer_width() != Ok(PointerWidth::U64)
        || triple.endianness() != Ok(Endianness::Little)
    {
        return Err(CompileError::InvalidTarget {
            triple: target.0.clone(),
            detail: "only 64-bit little-endian targets are supported".to_string(),
        });
    }

    let opt_str = match options.opt_level {
        OptLevel::Zero => "none",
        OptLevel::One | OptLevel::Two => "speed",
    };
    // Keep Cranelift's CLIF IR verifier enabled in debug/test builds (or when
    // `BAML_VERIFY_IR` is set), and skip it in release builds to avoid ~15%
    // codegen overhead once CLIF lowering is verified by tests.
    let enable_verifier = cfg!(debug_assertions) || std::env::var_os("BAML_VERIFY_IR").is_some();
    let mut flag_builder = settings::builder();
    for (name, value) in [
        ("opt_level", opt_str),
        (
            "enable_verifier",
            if enable_verifier { "true" } else { "false" },
        ),
        ("is_pic", if is_pic { "true" } else { "false" }),
        ("preserve_frame_pointers", "true"),
        ("enable_probestack", "true"),
        ("probestack_strategy", "inline"),
        // Reserve the target pinned register (`x21` on AArch64, `r15` on x86_64)
        // to carry `mutator: *mut Mutator` across internal BAML calls without
        // passing it as an explicit argument. Both registers are callee-saved in
        // AppleAarch64, SystemV, and WindowsFastcall and are saved/restored by
        // every C->BAML entry stub in `trampoline.rs`.
        ("enable_pinned_reg", "true"),
    ] {
        set_flag(&mut flag_builder, name, value)?;
    }

    let mut isa_builder = isa::lookup(triple.clone()).map_err(|e| CompileError::InvalidTarget {
        triple: target.0.clone(),
        detail: e.to_string(),
    })?;

    // Disable pointer authentication signing on AArch64 return addresses so raw
    // saved LR values on the stack match `baml_stack_maps` return-address entries.
    if matches!(triple.architecture, Architecture::Aarch64(_)) {
        set_flag(&mut isa_builder, "sign_return_address", "false")?;

        // Enable `FEAT_LSE2` single-copy 128-bit atomic `ldp`/`stp` ONLY on
        // Apple Silicon Darwin/macOS (guaranteed by Apple's arm64 ABI). All
        // other AArch64 targets (e.g. `aarch64-unknown-linux-gnu`) default to
        // portable `has_lse2 = false` regardless of the build host (`NB-73`),
        // unless explicitly requested via `isa_overrides`.
        let enable_lse2 = matches!(
            triple.operating_system,
            OperatingSystem::Darwin(_) | OperatingSystem::MacOSX(_)
        );
        set_flag(
            &mut isa_builder,
            "has_lse2",
            if enable_lse2 { "true" } else { "false" },
        )?;
    }

    // Enable `cmpxchg16b` on x86_64 so Cranelift natively lowers 128-bit atomic
    // `Value` slot operations (`atomic_load.i128`, `atomic_store.i128`, `atomic_cas.i128`).
    // Default `has_avx = false` (portable baseline regardless of build host,
    // `NB-73`); callers/tests may opt in explicitly via `isa_overrides`.
    if matches!(triple.architecture, Architecture::X86_64) {
        set_flag(&mut isa_builder, "has_cmpxchg16b", "true")?;
        set_flag(&mut isa_builder, "has_avx", "false")?;
    }

    for &(name, value) in isa_overrides {
        isa_builder
            .set(name, value)
            .map_err(|e| CompileError::Codegen(format!("failed to set ISA flag {name}: {e}")))?;
    }

    let flags = settings::Flags::new(flag_builder);
    isa_builder
        .finish(flags)
        .map_err(|e| CompileError::Codegen(format!("failed to build TargetIsa: {e}")))
}

/// Runs the full pure AOT compilation pipeline from [`LinkedMirProgram`] to
/// in-memory relocatable `.o` bytes.
pub(crate) fn compile_program(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    target: &TargetTriple,
    options: CompileOptions,
) -> Result<NativeObject, CompileError> {
    compile_program_with_isa_overrides(program, roots, pack, target, options, &[])
}

/// Internal compilation entry point allowing explicit ISA flag overrides in tests.
pub(crate) fn compile_program_with_isa_overrides(
    program: &LinkedMirProgram,
    roots: &CompileRoots,
    pack: Option<&PackMode>,
    target: &TargetTriple,
    options: CompileOptions,
    isa_overrides: &[(&str, &str)],
) -> Result<NativeObject, CompileError> {
    let isa = build_isa(target, options, true, isa_overrides)?;
    let c_conv = isa.default_call_conv();
    let frontend_config = isa.frontend_config();

    let obj_builder = ObjectBuilder::new(isa.clone(), "baml_program", default_libcall_names())
        .map_err(|e| CompileError::Module(e.to_string()))?;
    let mut module = ObjectModule::new(obj_builder);

    // 1. Reachability closure + deterministic symbol pre-declaration.
    let can_compile = reaches_runtime_compile(program, roots);
    let reach = if can_compile {
        let seeded = seed_language_roots(program, roots);
        reach::analyze_with(
            program,
            &seeded,
            ReachOptions {
                open_world: true,
                runtime_compile_natives: true,
            },
        )
    } else {
        reach::analyze(program, roots)
    };
    let symbols = CompiledSymbols::declare(
        &mut module,
        program,
        &reach,
        c_conv,
        pack.is_some(),
        can_compile,
    )?;
    let sharing = SharingAnalysis {
        escape: ProgramEscape::analyze(program),
        threads: thread_model(program, &reach, pack.is_some()),
    };

    // 2. Build the complete list of compilation jobs.
    let mut jobs: Vec<ScheduledJob> = Vec::new();

    for spec in &reach.funcs {
        let cl_id = symbols.internal_func_id(spec.id);
        let weight = spec.stmt_count + spec.block_count * 4 + 10;
        jobs.push(ScheduledJob {
            cl_func_id: cl_id,
            weight,
            job: CompileJob::MirFunc(spec.id),
        });
    }

    for &compiled_func_id in &reach.trampoline_funcs {
        let tramp_id = symbols.trampolines[&compiled_func_id];
        jobs.push(ScheduledJob {
            cl_func_id: tramp_id,
            weight: 4,
            job: CompileJob::Trampoline(compiled_func_id, TrampolineKind::Function),
        });
    }

    for (stub_id, spec) in symbols.all_anchor_specs(&reach) {
        jobs.push(ScheduledJob {
            cl_func_id: stub_id,
            weight: 2,
            job: CompileJob::AnchorStub(spec),
        });
    }

    // Class hook adapters in deterministic `reach.types` order.
    for &tid in &reach.types {
        let Some(hooks) = symbols.class_hook_funcs.get(&tid) else {
            continue;
        };
        let (self_kind, is_panic) = match &program.type_def(tid).1.decl {
            LocalTypeDecl::Class(cls) => {
                let kind = if cls.rust.is_some() || cls.rust_type__vm_only.is_some() {
                    HookSelfKind::RustInstance
                } else {
                    HookSelfKind::BamlInstance
                };
                (kind, cls.is_panic)
            }
            _ => (HookSelfKind::None, false),
        };
        for (kind, hook) in HookKind::ALL.into_iter().zip(hooks) {
            let Some((target, adapter_id)) = *hook else {
                continue;
            };
            let hook = |self_kind, min_arity| {
                CompileJob::Trampoline(
                    target,
                    TrampolineKind::ClassHook {
                        self_kind,
                        min_arity,
                    },
                )
            };
            let job = match kind {
                // `from_json(j)` receives JSON, not `self`.
                HookKind::FromJson => hook(HookSelfKind::None, 1),
                HookKind::Eq | HookKind::Hash => hook(self_kind, 2),
                HookKind::ToJson | HookKind::ToString => hook(self_kind, 1),
                HookKind::Cleanup => CompileJob::CleanupHook(
                    target,
                    self_kind,
                    CleanupHeader::Static(instance_value_header(tid, is_panic)),
                ),
            };
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job,
            });
        }
    }

    jobs.push(ScheduledJob {
        cl_func_id: symbols.program_init_fn.expect("program_init_fn"),
        weight: 5,
        job: CompileJob::ProgramInit,
    });
    if let Some((main_fn, rt_main)) = symbols.c_main_fn {
        jobs.push(ScheduledJob {
            cl_func_id: main_fn,
            weight: 2,
            job: CompileJob::CMain { rt_main },
        });
    }

    // 3. Longest-first scheduling for balanced parallel utilization.
    jobs.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.cl_func_id.as_u32().cmp(&b.cl_func_id.as_u32()))
    });

    let isa_ref = isa.as_ref();
    #[cfg(any(debug_assertions, test))]
    let non_safepoint_funcs = symbols.non_safepoint_func_ids();
    let mut compiled_units: Vec<CompiledUnit> = jobs
        .par_iter()
        .map_init(
            || (Context::new(), FunctionBuilderContext::new()),
            |(ctx, fb_ctx), sched| -> Result<CompiledUnit, CompileError> {
                let mut source_locs = Vec::new();
                let ir_func = match &sched.job {
                    CompileJob::MirFunc(compiled_func_id) => {
                        let spec = &reach.funcs[compiled_func_id.as_usize()];
                        let lowered = lower_mir_function(
                            program,
                            &reach,
                            &symbols,
                            spec,
                            options.profile,
                            &sharing,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?;
                        #[cfg(any(debug_assertions, test))]
                        crate::gc_verify::verify_gc_safepoints(
                            &lowered.func,
                            &format!("{} ({})", spec.symbol_name, spec.display_name),
                            &non_safepoint_funcs,
                            &lowered.known_scalar_values,
                        )
                        .map_err(|e| CompileError::Codegen(e.to_string()))?;
                        source_locs = lowered.source_locs;
                        lowered.func
                    }
                    &CompileJob::Trampoline(compiled_func_id, kind) => {
                        trampoline::build_trampoline(
                            sched.cl_func_id,
                            &reach.funcs[compiled_func_id.as_usize()],
                            kind,
                            &reach,
                            &symbols,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?
                    }
                    CompileJob::AnchorStub(spec) => trampoline::build_anchor_stub(
                        sched.cl_func_id,
                        spec,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                    &CompileJob::CleanupHook(compiled_func_id, self_kind, header) => {
                        trampoline::build_cleanup_hook_adapter(
                            sched.cl_func_id,
                            &reach.funcs[compiled_func_id.as_usize()],
                            self_kind,
                            header,
                            &reach,
                            &symbols,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?
                    }
                    CompileJob::ProgramInit => {
                        trampoline::build_program_init(&reach, &symbols, fb_ctx, frontend_config)
                    }
                    CompileJob::ScionInit => trampoline::build_scion_package_init(
                        sched.cl_func_id,
                        &reach,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                    &CompileJob::CMain { rt_main } => trampoline::build_c_main(
                        sched.cl_func_id,
                        rt_main,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                };

                let clif = options.emit_clif.then(|| format!("{}", ir_func.display()));

                ctx.clear();
                ctx.func = ir_func;
                ctx.set_disasm(options.emit_disassembly);
                let mut ctrl_plane = ControlPlane::default();
                let _ = ctx
                    .compile(isa_ref, &mut ctrl_plane)
                    .map_err(|e| CompileError::Codegen(format!("{e:?}")))?;
                let compiled = ctx
                    .compiled_code()
                    .expect("compiled_code populated after compile");
                verify_tail_call_frame_invariant(&ctx.func, compiled)?;

                let alignment = u64::from(compiled.buffer.min_alignment);
                let bytes = compiled.buffer.data().to_vec();
                let relocs: Vec<ModuleReloc> = compiled
                    .buffer
                    .relocs()
                    .iter()
                    .map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, sched.cl_func_id))
                    .collect();

                // Extract per-call-site GC stack maps.
                let mut stack_maps = Vec::new();
                for (ret_offset, _frame_size, umap) in compiled.buffer.user_stack_maps() {
                    let mut slots: Vec<u32> = Vec::new();
                    for (ty, sp_off) in umap.entries() {
                        let encoded = if ty == types::I128 {
                            #[allow(clippy::cast_possible_truncation)]
                            {
                                sp_off | (STACK_MAP_VALUE as u32)
                            }
                        } else {
                            sp_off
                        };
                        slots.push(encoded);
                    }
                    slots.sort_unstable();
                    slots.dedup();
                    if !slots.is_empty() {
                        stack_maps.push((*ret_offset, slots));
                    }
                }
                stack_maps.sort_unstable_by_key(|(off, _)| *off);

                let mut src_ranges: Vec<(u32, u32, u32)> = Vec::new();
                if !source_locs.is_empty() {
                    let base_loc = ctx.func.params.base_srcloc();
                    for sl in compiled.buffer.get_srclocs_sorted() {
                        if sl.start >= sl.end {
                            continue;
                        }
                        let abs = if sl.loc.is_abs() {
                            sl.loc.as_abs()
                        } else {
                            sl.loc.relocate(base_loc)
                        };
                        if abs.is_default() {
                            continue;
                        }
                        let loc_idx = abs.bits();
                        if (loc_idx as usize) >= source_locs.len() {
                            continue;
                        }
                        if let Some(last) = src_ranges.last_mut()
                            && last.2 == loc_idx
                            && last.1 == sl.start
                        {
                            last.1 = sl.end;
                        } else {
                            src_ranges.push((sl.start, sl.end, loc_idx));
                        }
                    }
                }

                let disasm = if options.emit_disassembly {
                    compiled.vcode.clone()
                } else {
                    None
                };

                Ok(CompiledUnit {
                    cl_func_id: sched.cl_func_id,
                    alignment,
                    bytes,
                    relocs,
                    stack_maps,
                    src_ranges,
                    source_locs,
                    clif,
                    disasm,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()?;

    // 4. Sort sequentially by `CraneliftFuncId` for 100% deterministic object emission.
    compiled_units.sort_unstable_by_key(|u| u.cl_func_id.as_u32());

    let function_count = compiled_units.len();
    let mut all_stack_maps = Vec::new();
    let mut fn_code_sizes = rustc_hash::FxHashMap::default();
    let mut fn_debug_maps = rustc_hash::FxHashMap::default();
    let mut clif_buf = options.emit_clif.then(String::new);
    let mut disasm_buf = options.emit_disassembly.then(String::new);

    for unit in compiled_units {
        fn_code_sizes.insert(
            unit.cl_func_id,
            u32::try_from(unit.bytes.len()).unwrap_or(u32::MAX),
        );
        if !unit.source_locs.is_empty() {
            fn_debug_maps.insert(
                unit.cl_func_id,
                rodata::FuncDebugInfo {
                    src_ranges: unit.src_ranges,
                    source_locs: unit.source_locs,
                },
            );
        }
        module
            .define_function_bytes(unit.cl_func_id, unit.alignment, &unit.bytes, &unit.relocs)
            .map_err(|e| CompileError::Module(e.to_string()))?;

        if !unit.stack_maps.is_empty() {
            all_stack_maps.push(FuncStackMaps {
                func_id: unit.cl_func_id,
                sites: unit.stack_maps,
            });
        }
        if let (Some(buf), Some(text)) = (clif_buf.as_mut(), unit.clif) {
            buf.push_str(&text);
            buf.push('\n');
        }
        if let (Some(buf), Some(text)) = (disasm_buf.as_mut(), unit.disasm) {
            buf.push_str(&text);
            buf.push('\n');
        }
    }

    // 5. Emit `baml_stack_maps` and all static `.rodata` descriptors.
    rodata::emit_stack_maps(&mut module, &symbols, &all_stack_maps)?;
    rodata::emit_all_rodata(
        &mut module,
        program,
        roots,
        pack,
        sharing.threads,
        &reach,
        &symbols,
        &fn_code_sizes,
        &fn_debug_maps,
    )?;

    let product = module.finish();
    let object = product
        .emit()
        .map_err(|e| CompileError::Object(e.to_string()))?;

    Ok(NativeObject {
        object,
        static_meta_bytes: symbols
            .static_meta_plan
            .expect("static_meta_plan")
            .meta_bytes,
        target: target.clone(),
        functions: function_count,
        needs_io_runtime: reach.needs_io_runtime(),
        reaches_runtime_compile: can_compile,
        needed_rust_crates: reach.needed_rust_crates,
        needed_rust_crate_targets: reach.needed_rust_crate_targets,
        clif: clif_buf,
        disassembly: disasm_buf,
    })
}

/// Compiles a single dynamically-linked package ([`DynamicPackagePlan`]) into a
/// position-independent [`Scion`] (`ArenaImage` + native machine code + GC stack maps)
/// via [`ScionModule`] for `reflect.Package.compile`.
#[allow(clippy::too_many_lines)]
pub(crate) fn compile_dynamic_scion(
    plan: &DynamicPackagePlan<'_>,
    surface_bytes: Vec<u8>,
    target: &TargetTriple,
    options: CompileOptions,
) -> Result<Scion, CompileError> {
    let program = plan.program;
    let isa = build_isa(target, options, false, &[])?;
    let c_conv = isa.default_call_conv();
    let frontend_config = isa.frontend_config();

    let mut module =
        ScionModule::new(isa.clone()).map_err(|e| CompileError::Module(e.to_string()))?;

    // 1. Open-world reachability rooted at every callable and global of the new package.
    // `CompileRoots::root_package` already includes all user-callable free functions and globals;
    // add macros, methods, interface defaults, and impl methods in O(N) using a seen set.
    let root_pkg = program.package(plan.root_package());
    let mut roots = CompileRoots::root_package(program);
    let mut seen_funcs: rustc_hash::FxHashSet<baml_bcu::FuncId> =
        roots.funcs.iter().copied().collect();
    for raw_fid in root_pkg.func_range.clone() {
        let fid = baml_bcu::FuncId::new(raw_fid);
        let lf = &program.func(fid).1;
        if !matches!(lf.body.kind, baml_bcu::mir::MirFunctionKind::Bytecode(_)) {
            continue;
        }
        let expose = match &lf.key {
            baml_bcu::FuncKey::Free(_) => lf.body.origin.is_exported(),
            baml_bcu::FuncKey::Method { .. }
            | baml_bcu::FuncKey::InterfaceDefault { .. }
            | baml_bcu::FuncKey::DefaultImplMethod { .. }
            | baml_bcu::FuncKey::ImplMethod { .. } => true,
            _ => false,
        };
        if expose && seen_funcs.insert(fid) {
            roots.funcs.push(fid);
        }
    }
    let reach = reach::analyze_with(
        program,
        &roots,
        ReachOptions {
            open_world: true,
            runtime_compile_natives: true,
        },
    );

    // 2. Declare functions, bake declarations into `module.arena()`, and register patch slots.
    let symbols = CompiledSymbols::declare_scion(&mut module, plan, surface_bytes, &reach, c_conv)?;
    // Code compiled at run time joins a program that may already run tasks in
    // parallel.
    let sharing = SharingAnalysis {
        escape: ProgramEscape::analyze(program),
        threads: ThreadModel::Multi,
    };
    let scion_slots = symbols.scion.as_ref().expect("scion slots present");

    // 3. Build compilation jobs for all local BAML functions, trampolines, anchor stubs, hooks, and `$init`.
    let mut jobs: Vec<ScheduledJob<'_>> = Vec::new();
    for spec in &reach.funcs {
        let cl_id = symbols.internal_func_id(spec.id);
        let weight = spec.stmt_count + spec.block_count * 4 + 10;
        jobs.push(ScheduledJob {
            cl_func_id: cl_id,
            weight,
            job: CompileJob::MirFunc(spec.id),
        });
    }
    for &compiled_func_id in &reach.trampoline_funcs {
        let tramp_id = symbols.trampolines[&compiled_func_id];
        jobs.push(ScheduledJob {
            cl_func_id: tramp_id,
            weight: 4,
            job: CompileJob::Trampoline(compiled_func_id, TrampolineKind::Function),
        });
    }
    for (stub_id, spec) in symbols.all_anchor_specs(&reach) {
        jobs.push(ScheduledJob {
            cl_func_id: stub_id,
            weight: 2,
            job: CompileJob::AnchorStub(spec),
        });
    }
    for &tid in &reach.types {
        let Some(hooks) = symbols.class_hook_funcs.get(&tid) else {
            continue;
        };
        let (self_kind, is_panic) = match &program.type_def(tid).1.decl {
            LocalTypeDecl::Class(cls) => {
                let kind = if cls.rust.is_some() || cls.rust_type__vm_only.is_some() {
                    HookSelfKind::RustInstance
                } else {
                    HookSelfKind::BamlInstance
                };
                (kind, cls.is_panic)
            }
            _ => (HookSelfKind::None, false),
        };
        for (kind, hook) in HookKind::ALL.into_iter().zip(hooks) {
            let Some((target_fn, adapter_id)) = *hook else {
                continue;
            };
            let hook_job = |sk, min_arity| {
                CompileJob::Trampoline(
                    target_fn,
                    TrampolineKind::ClassHook {
                        self_kind: sk,
                        min_arity,
                    },
                )
            };
            let job = match kind {
                HookKind::FromJson => hook_job(HookSelfKind::None, 1),
                HookKind::Eq | HookKind::Hash => hook_job(self_kind, 2),
                HookKind::ToJson | HookKind::ToString => hook_job(self_kind, 1),
                HookKind::Cleanup => CompileJob::CleanupHook(
                    target_fn,
                    self_kind,
                    CleanupHeader::ScionSlot {
                        tag_slot: scion_slots.type_tag_slots[&tid],
                        is_panic,
                    },
                ),
            };
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job,
            });
        }
    }
    if let Some(init_fn) = symbols.program_init_fn {
        jobs.push(ScheduledJob {
            cl_func_id: init_fn,
            weight: 5,
            job: CompileJob::ScionInit,
        });
    }

    jobs.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.cl_func_id.as_u32().cmp(&b.cl_func_id.as_u32()))
    });

    let isa_ref = isa.as_ref();
    #[cfg(any(debug_assertions, test))]
    let non_safepoint_funcs = symbols.non_safepoint_func_ids();
    let mut compiled_units: Vec<CompiledUnit> = jobs
        .par_iter()
        .map_init(
            || (Context::new(), FunctionBuilderContext::new()),
            |(ctx, fb_ctx), sched| -> Result<CompiledUnit, CompileError> {
                let ir_func = match &sched.job {
                    CompileJob::MirFunc(compiled_func_id) => {
                        let spec = &reach.funcs[compiled_func_id.as_usize()];
                        let lowered = lower_mir_function(
                            program,
                            &reach,
                            &symbols,
                            spec,
                            options.profile,
                            &sharing,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?;
                        #[cfg(any(debug_assertions, test))]
                        crate::gc_verify::verify_gc_safepoints(
                            &lowered.func,
                            &format!("{} ({})", spec.symbol_name, spec.display_name),
                            &non_safepoint_funcs,
                            &lowered.known_scalar_values,
                        )
                        .map_err(|e| CompileError::Codegen(e.to_string()))?;
                        lowered.func
                    }
                    &CompileJob::Trampoline(compiled_func_id, kind) => {
                        trampoline::build_trampoline(
                            sched.cl_func_id,
                            &reach.funcs[compiled_func_id.as_usize()],
                            kind,
                            &reach,
                            &symbols,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?
                    }
                    CompileJob::AnchorStub(spec) => trampoline::build_anchor_stub(
                        sched.cl_func_id,
                        spec,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                    &CompileJob::CleanupHook(compiled_func_id, self_kind, header) => {
                        trampoline::build_cleanup_hook_adapter(
                            sched.cl_func_id,
                            &reach.funcs[compiled_func_id.as_usize()],
                            self_kind,
                            header,
                            &reach,
                            &symbols,
                            fb_ctx,
                            frontend_config,
                        )
                        .map_err(CompileError::UnsupportedMir)?
                    }
                    CompileJob::ScionInit => trampoline::build_scion_package_init(
                        sched.cl_func_id,
                        &reach,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                    CompileJob::ProgramInit | CompileJob::CMain { .. } => {
                        unreachable!("static-only job in scion compilation")
                    }
                };

                ctx.clear();
                ctx.func = ir_func;
                let mut ctrl_plane = ControlPlane::default();
                let _ = ctx
                    .compile(isa_ref, &mut ctrl_plane)
                    .map_err(|e| CompileError::Codegen(format!("{e:?}")))?;
                let compiled = ctx
                    .compiled_code()
                    .expect("compiled_code populated after compile");
                verify_tail_call_frame_invariant(&ctx.func, compiled)?;

                let alignment = u64::from(compiled.buffer.min_alignment);
                let bytes = compiled.buffer.data().to_vec();
                let relocs: Vec<ModuleReloc> = compiled
                    .buffer
                    .relocs()
                    .iter()
                    .map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, sched.cl_func_id))
                    .collect();

                let mut stack_maps = Vec::new();
                for (ret_offset, _frame_size, umap) in compiled.buffer.user_stack_maps() {
                    let mut slots: Vec<u32> = Vec::new();
                    for (ty, sp_off) in umap.entries() {
                        let encoded = if ty == types::I128 {
                            #[allow(clippy::cast_possible_truncation)]
                            {
                                sp_off | (STACK_MAP_VALUE as u32)
                            }
                        } else {
                            sp_off
                        };
                        slots.push(encoded);
                    }
                    slots.sort_unstable();
                    slots.dedup();
                    if !slots.is_empty() {
                        stack_maps.push((*ret_offset, slots));
                    }
                }
                stack_maps.sort_unstable_by_key(|(off, _)| *off);

                Ok(CompiledUnit {
                    cl_func_id: sched.cl_func_id,
                    alignment,
                    bytes,
                    relocs,
                    stack_maps,
                    src_ranges: Vec::new(),
                    source_locs: Vec::new(),
                    clif: None,
                    disasm: None,
                })
            },
        )
        .collect::<Result<Vec<_>, _>>()?;

    compiled_units.sort_unstable_by_key(|u| u.cl_func_id.as_u32());

    let mut stack_maps_input: Vec<(CraneliftFuncId, Vec<StackMapSite>)> = Vec::new();
    for unit in compiled_units {
        module
            .define_function_bytes(unit.cl_func_id, unit.alignment, &unit.bytes, &unit.relocs)
            .map_err(|e| CompileError::Module(e.to_string()))?;
        if !unit.stack_maps.is_empty() {
            stack_maps_input.push((
                unit.cl_func_id,
                unit.stack_maps
                    .into_iter()
                    .map(|(return_offset, slots)| StackMapSite {
                        return_offset,
                        slots,
                    })
                    .collect(),
            ));
        }
    }

    let mut finished = module
        .finish(stack_maps_input)
        .map_err(|e| CompileError::Object(e.to_string()))?;
    finished.scion.interface_meta = scion_slots
        .interface_meta
        .iter()
        .map(|(alloc, assoc_names, requires)| {
            let interface = finished
                .address(*alloc)
                .map_err(|e| CompileError::Object(e.to_string()))?;
            Ok(bex2_abi::ScionInterfaceMeta {
                interface,
                assoc_names: assoc_names.clone(),
                requires: requires.clone(),
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    Ok(finished.scion)
}

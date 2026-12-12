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
use baml_mir_linker::LinkedMirProgram;
use bex2_abi::STACK_MAP_VALUE;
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
    lower::lower_mir_function,
    reach::{self, CompiledFuncId},
    rodata::{self, FuncStackMaps, instance_value_header},
    symbols::CompiledSymbols,
    trampoline::{self, HookSelfKind},
};

enum CompileJob {
    MirFunc(CompiledFuncId),
    Trampoline(CompiledFuncId, CraneliftFuncId),
    AnchorStub(usize),
    ClassHook(CraneliftFuncId, CompiledFuncId, HookSelfKind, usize),
    CleanupHook(CraneliftFuncId, CompiledFuncId, HookSelfKind, u64),
    ProgramInit,
    SafepointPollSlow,
    SafepointOrOverflowSlow,
    CMain,
}

struct ScheduledJob {
    cl_func_id: CraneliftFuncId,
    weight: usize,
    job: CompileJob,
}

struct CompiledUnit {
    cl_func_id: CraneliftFuncId,
    alignment: u64,
    bytes: Vec<u8>,
    relocs: Vec<ModuleReloc>,
    stack_maps: Vec<(u32, Vec<u32>)>,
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

/// Builds the Cranelift [`OwnedTargetIsa`] for `target` and `options`.
fn build_isa(
    target: &TargetTriple,
    options: CompileOptions,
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

    let mut flag_builder = settings::builder();
    let opt_str = match options.opt_level {
        OptLevel::Zero => "none",
        OptLevel::One | OptLevel::Two => "speed",
    };
    flag_builder
        .set("opt_level", opt_str)
        .map_err(|e| CompileError::Codegen(format!("failed to set opt_level: {e}")))?;
    flag_builder
        .set("is_pic", "true")
        .map_err(|e| CompileError::Codegen(format!("failed to set is_pic: {e}")))?;
    flag_builder
        .set("preserve_frame_pointers", "true")
        .map_err(|e| {
            CompileError::Codegen(format!("failed to set preserve_frame_pointers: {e}"))
        })?;
    flag_builder
        .set("enable_probestack", "true")
        .map_err(|e| CompileError::Codegen(format!("failed to set enable_probestack: {e}")))?;
    flag_builder
        .set("probestack_strategy", "inline")
        .map_err(|e| CompileError::Codegen(format!("failed to set probestack_strategy: {e}")))?;
    // Reserve the target pinned register (`x21` on AArch64, `r15` on x86_64)
    // to carry `mutator: *mut Mutator` across internal BAML calls without
    // passing it as an explicit argument. Both registers are callee-saved in
    // AppleAarch64, SystemV, and WindowsFastcall and are saved/restored by
    // every C->BAML entry stub in `trampoline.rs`.
    flag_builder
        .set("enable_pinned_reg", "true")
        .map_err(|e| CompileError::Codegen(format!("failed to set enable_pinned_reg: {e}")))?;

    let mut isa_builder = isa::lookup(triple.clone()).map_err(|e| CompileError::InvalidTarget {
        triple: target.0.clone(),
        detail: e.to_string(),
    })?;

    // Disable pointer authentication signing on AArch64 return addresses so raw
    // saved LR values on the stack match `baml_stack_maps` return-address entries.
    if matches!(triple.architecture, Architecture::Aarch64(_)) {
        isa_builder
            .set("sign_return_address", "false")
            .map_err(|e| {
                CompileError::Codegen(format!("failed to set sign_return_address: {e}"))
            })?;

        // Enable `FEAT_LSE2` single-copy 128-bit atomic `ldp`/`stp` ONLY on
        // Apple Silicon Darwin/macOS (guaranteed by Apple's arm64 ABI). All
        // other AArch64 targets (e.g. `aarch64-unknown-linux-gnu`) default to
        // portable `has_lse2 = false` regardless of the build host (`NB-73`),
        // unless explicitly requested via `isa_overrides`.
        let enable_lse2 = matches!(
            triple.operating_system,
            OperatingSystem::Darwin(_) | OperatingSystem::MacOSX(_)
        );
        isa_builder
            .set("has_lse2", if enable_lse2 { "true" } else { "false" })
            .map_err(|e| CompileError::Codegen(format!("failed to set has_lse2: {e}")))?;

        // `int` division and remainder check for a zero divisor before the
        // `sdiv`/`srem` (it panics), and wrap `i64::MIN / -1` to `i64::MIN`,
        // which is exactly what AArch64 `sdiv` computes, so Cranelift adds no
        // checks of its own.
        isa_builder
            .set("sdiv_unchecked", "true")
            .map_err(|e| CompileError::Codegen(format!("failed to set sdiv_unchecked: {e}")))?;
    }

    // Enable `cmpxchg16b` on x86_64 so Cranelift natively lowers 128-bit atomic
    // `Value` slot operations (`atomic_load.i128`, `atomic_store.i128`, `atomic_cas.i128`).
    // Default `has_avx = false` (portable baseline regardless of build host,
    // `NB-73`); callers/tests may opt in explicitly via `isa_overrides`.
    if matches!(triple.architecture, Architecture::X86_64) {
        isa_builder
            .set("has_cmpxchg16b", "true")
            .map_err(|e| CompileError::Codegen(format!("failed to set has_cmpxchg16b: {e}")))?;
        isa_builder
            .set("has_avx", "false")
            .map_err(|e| CompileError::Codegen(format!("failed to set has_avx: {e}")))?;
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
    let isa = build_isa(target, options, isa_overrides)?;
    let c_conv = isa.default_call_conv();
    let frontend_config = isa.frontend_config();

    let obj_builder = ObjectBuilder::new(isa.clone(), "baml_program", default_libcall_names())
        .map_err(|e| CompileError::Module(e.to_string()))?;
    let mut module = ObjectModule::new(obj_builder);

    // 1. Reachability closure + deterministic symbol pre-declaration.
    let reach = reach::analyze(program, roots);
    let symbols =
        CompiledSymbols::declare(&mut module, program, &reach, c_conv, true, pack.is_some())?;

    // 2. Build the complete list of compilation jobs.
    let anchor_specs = symbols.all_anchor_specs(&reach);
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
            job: CompileJob::Trampoline(compiled_func_id, tramp_id),
        });
    }

    for (idx, spec) in anchor_specs.iter().enumerate() {
        let stub_id = spec.anchor_func_id.expect("anchor spec has stub id");
        jobs.push(ScheduledJob {
            cl_func_id: stub_id,
            weight: 2,
            job: CompileJob::AnchorStub(idx),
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
        if let Some((fid, adapter_id)) = hooks.from_json {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                // `from_json(j)` receives JSON, not `self`.
                job: CompileJob::ClassHook(
                    adapter_id,
                    target_compiled_func_id,
                    HookSelfKind::None,
                    1,
                ),
            });
        }
        if let Some((fid, adapter_id)) = hooks.to_json {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job: CompileJob::ClassHook(adapter_id, target_compiled_func_id, self_kind, 1),
            });
        }
        if let Some((fid, adapter_id)) = hooks.eq {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job: CompileJob::ClassHook(adapter_id, target_compiled_func_id, self_kind, 2),
            });
        }
        if let Some((fid, adapter_id)) = hooks.hash {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job: CompileJob::ClassHook(adapter_id, target_compiled_func_id, self_kind, 2),
            });
        }
        if let Some((fid, adapter_id)) = hooks.to_string {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job: CompileJob::ClassHook(adapter_id, target_compiled_func_id, self_kind, 1),
            });
        }
        if let Some((fid, adapter_id)) = hooks.cleanup {
            let target_compiled_func_id = reach.top_level_funcs[&fid];
            let inst_hdr_bits = instance_value_header(tid, is_panic);
            jobs.push(ScheduledJob {
                cl_func_id: adapter_id,
                weight: 3,
                job: CompileJob::CleanupHook(
                    adapter_id,
                    target_compiled_func_id,
                    self_kind,
                    inst_hdr_bits,
                ),
            });
        }
    }

    jobs.push(ScheduledJob {
        cl_func_id: symbols.program_init_fn,
        weight: 5,
        job: CompileJob::ProgramInit,
    });
    jobs.push(ScheduledJob {
        cl_func_id: symbols.runtime.safepoint_poll_slow,
        weight: 1,
        job: CompileJob::SafepointPollSlow,
    });
    jobs.push(ScheduledJob {
        cl_func_id: symbols.runtime.safepoint_or_overflow_slow,
        weight: 1,
        job: CompileJob::SafepointOrOverflowSlow,
    });
    if let Some((main_fn, _)) = symbols.c_main_fn {
        jobs.push(ScheduledJob {
            cl_func_id: main_fn,
            weight: 2,
            job: CompileJob::CMain,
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
                let ir_func = match &sched.job {
                    CompileJob::MirFunc(compiled_func_id) => {
                        let spec = &reach.funcs[compiled_func_id.as_usize()];
                        let lowered = lower_mir_function(
                            program,
                            &reach,
                            &symbols,
                            spec,
                            options.profile,
                            fb_ctx,
                            isa_ref,
                        )
                        .map_err(CompileError::UnsupportedMir)?;
                        #[cfg(any(debug_assertions, test))]
                        crate::gc_verify::verify_gc_safepoints(
                            &lowered.func,
                            &format!("{} ({})", spec.symbol_name, spec.display_name),
                            &non_safepoint_funcs,
                            &lowered.known_scalar_values,
                            &lowered.call_output_slots,
                        )
                        .map_err(|e| CompileError::Codegen(e.to_string()))?;
                        lowered.func
                    }
                    CompileJob::Trampoline(compiled_func_id, tramp_id) => {
                        let spec = &reach.funcs[compiled_func_id.as_usize()];
                        trampoline::build_trampoline(
                            spec,
                            *tramp_id,
                            &reach,
                            &symbols,
                            fb_ctx,
                            frontend_config,
                        )
                    }
                    CompileJob::AnchorStub(idx) => trampoline::build_anchor_stub(
                        anchor_specs[*idx],
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    ),
                    CompileJob::ClassHook(
                        adapter_id,
                        target_compiled_func_id,
                        self_kind,
                        min_arity,
                    ) => trampoline::build_class_hook_trampoline(
                        *adapter_id,
                        &reach.funcs[target_compiled_func_id.as_usize()],
                        *self_kind,
                        *min_arity,
                        &reach,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    )
                    .map_err(CompileError::UnsupportedMir)?,
                    CompileJob::CleanupHook(
                        adapter_id,
                        target_compiled_func_id,
                        self_kind,
                        inst_hdr_bits,
                    ) => trampoline::build_cleanup_hook_adapter(
                        *adapter_id,
                        &reach.funcs[target_compiled_func_id.as_usize()],
                        *self_kind,
                        *inst_hdr_bits,
                        &reach,
                        &symbols,
                        fb_ctx,
                        frontend_config,
                    )
                    .map_err(CompileError::UnsupportedMir)?,
                    CompileJob::ProgramInit => {
                        trampoline::build_program_init(&reach, &symbols, fb_ctx, frontend_config)
                    }
                    CompileJob::SafepointPollSlow => trampoline::build_safepoint_slow(
                        &symbols,
                        symbols.runtime.safepoint_poll_slow,
                        &symbols.runtime.safepoint_poll,
                        fb_ctx,
                        frontend_config,
                    ),
                    CompileJob::SafepointOrOverflowSlow => trampoline::build_safepoint_slow(
                        &symbols,
                        symbols.runtime.safepoint_or_overflow_slow,
                        &symbols.runtime.safepoint_or_overflow,
                        fb_ctx,
                        frontend_config,
                    ),
                    CompileJob::CMain => {
                        trampoline::build_c_main(&symbols, fb_ctx, frontend_config)
                    }
                };

                let clif = options.emit_clif.then(|| match &sched.job {
                    CompileJob::MirFunc(id) => {
                        let spec = &reach.funcs[id.as_usize()];
                        format!(
                            "; {} {}\n{}",
                            spec.symbol_name,
                            spec.display_name,
                            ir_func.display()
                        )
                    }
                    _ => format!("{}", ir_func.display()),
                });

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
    let mut clif_buf = options.emit_clif.then(String::new);
    let mut disasm_buf = options.emit_disassembly.then(String::new);

    for unit in compiled_units {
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
    rodata::emit_all_rodata(&mut module, program, roots, pack, &reach, &symbols)?;

    let product = module.finish();
    let object = product
        .emit()
        .map_err(|e| CompileError::Object(e.to_string()))?;

    Ok(NativeObject {
        object,
        static_meta_bytes: symbols.static_meta_plan.meta_bytes,
        target: target.clone(),
        functions: function_count,
        needs_io_runtime: reach.needs_io_runtime,
        needed_rust_crates: reach.needed_rust_crates,
        clif: clif_buf,
        disassembly: disasm_buf,
    })
}

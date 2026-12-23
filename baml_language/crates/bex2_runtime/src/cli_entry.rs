//! Lean CLI `argv` dispatcher for `baml pack` standalone executables and C `main`.
//!
//! Reads the static [`ExportTable`] and [`PackDispatch`] tables emitted by
//! `baml_cranelift`, validates `EXPORT_TABLE_VERSION`, initializes the [`OSWorker`]
//! and shared `Runtime`, parses CLI flags / `--json-args` (rooting all parsed
//! arguments in place across GC while invoking custom BAML `FromJson` hooks),
//! calls the selected function's uniform [`bex2_abi::TrampolineFn`],
//! and formats output or uncaught exceptions cleanly.

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use std::ffi::c_void;
use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_int},
    io::Write,
    ptr,
    sync::Arc,
};

use baml_type::{Literal, RealizedTy};
use bex2_abi::{
    EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, HOOK_STEP_DONE,
    HOOK_STEP_TAIL_CALL, HookStepOut, OSWorker, PACK_MODE_LIBRARY, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget, ProgramInitFn, TrampolineFn, UnwindTable,
    WellKnownClass, array_storage_data_ptr, instance_slots_ptr, telemetry::TraceOutcome,
    value_as_raw_ptr, value_layout, value_to_parts,
};
use bex2_heap::StackMaps;
use bex2_heap_types::{
    ArrayObject, EnumObject, InstanceObject, ObjectLayout, TypeHead, TypeObject, Value,
    usize_from_u64,
};
use bex2_scheduler::Scheduler;

use crate::{
    json::{JsonReadOpts, parse_enum_variant_str},
    ops::{
        format_stack_trace_value, format_value_to_string, raw_str, read_inst_slot, read_str,
        snapshot_array_len_and_storage,
    },
    resumable::{
        baml_rt_driver_resume, baml_rt_json_stringify_start, baml_rt_value_to_string_start,
        start_json_parse_from_node, start_json_parse_from_str,
    },
};

struct CliSession {
    scheduler: Option<Arc<Scheduler>>,
    worker: Box<OSWorker>,
    outcome: TraceOutcome,
    #[cfg(not(target_arch = "wasm32"))]
    telemetry: crate::telemetry_session::NativeTelemetrySession,
}

impl Drop for CliSession {
    fn drop(&mut self) {
        if let Some(sched) = self.scheduler.take() {
            // Park `worker` in `IN_NATIVE` while detaching and dropping the
            // scheduler so an in-flight STW GC on a background worker cannot
            // deadlock waiting for `worker` to reach a safepoint.
            self.worker.in_native(|| {
                sched.detach();
                drop(sched);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let outcome = if std::thread::panicking() {
                TraceOutcome::Panic
            } else {
                self.outcome
            };
            if let Some(warning) = self.telemetry.close(Some(outcome)) {
                crate::telemetry_session::write_warning(&warning);
            }
        }
    }
}

/// Drives a resumable runtime operation (`baml_rt_*_start`) from CLI entry code
/// (`NB-52`).
///
/// Fast-path calls (`HOOK_STEP_DONE`) execute synchronously with zero task
/// overhead; any BAML hook call (`HOOK_STEP_CALL` / `HOOK_STEP_TAIL_CALL`) runs
/// on a clean zero-Rust-frame [`bex2_scheduler::BexTask`] so hooks can freely
/// preempt, suspend, or migrate across workers.
unsafe fn run_driver_in_cli(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    start_fn: impl FnOnce(&mut OSWorker, &mut HookStepOut) -> u8,
) -> Value {
    let mut step = HookStepOut::ZERO;
    let mut status = start_fn(worker, &mut step);
    while status != HOOK_STEP_DONE {
        let mark = worker.root_mark();
        let r_state = worker.push_root(step.state_or_result);
        let r_roots = worker.push_root(step.roots);
        let r_ta = worker.push_root(step.type_args_arr);

        #[allow(clippy::cast_possible_truncation)]
        let argc = (step.argc as usize).min(step.args.len());
        let mut args_buf = step.args;
        #[allow(clippy::cast_possible_truncation)]
        let type_arg_count = step.type_arg_count as usize;
        let mut ta_buf: Vec<Value> = if type_arg_count == 0 {
            Vec::new()
        } else {
            let ta_arr = worker.get_root(r_ta);
            let arr_ptr = value_as_raw_ptr(ta_arr).cast::<ArrayObject>();
            let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
            let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
            let take = type_arg_count.min(len);
            (0..take)
                .map(|i| unsafe { (*data.add(i)).get_relaxed() })
                .collect()
        };

        let ext_mark = worker.external_root_mark();
        let args_base = args_buf.as_mut_ptr();
        for i in 0..argc {
            unsafe { worker.push_external_value_root(args_base.add(i)) };
        }
        let ta_base = ta_buf.as_mut_ptr();
        for i in 0..ta_buf.len() {
            unsafe { worker.push_external_value_root(ta_base.add(i)) };
        }

        let trampoline: TrampolineFn = unsafe { std::mem::transmute(step.fn_ptr) };
        let ta_ptr = if ta_buf.is_empty() {
            ptr::null()
        } else {
            ta_base.cast_const()
        };
        let ta_len = ta_buf.len();

        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        let hook_ret = unsafe {
            scheduler.run_root_task_with_type_args(
                worker,
                trampoline,
                args_base.cast_const(),
                argc,
                ta_ptr,
                ta_len,
            )
        };
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        let hook_ret = {
            let prev_direct_tid = worker.replace_direct_task_id(0);
            let mut out_val = Value::NULL;
            let w_ptr = ptr::from_mut(worker).cast::<c_void>();
            unsafe {
                trampoline(
                    w_ptr,
                    args_base.cast_const(),
                    argc,
                    &raw mut out_val,
                    ta_ptr,
                    ta_len,
                );
            }
            worker.replace_direct_task_id(prev_direct_tid);
            out_val
        };

        worker.pop_external_roots_to(ext_mark);
        drop(ta_buf);

        if status == HOOK_STEP_TAIL_CALL {
            worker.pop_roots_to(mark);
            return hook_ret;
        }

        let cur_state = worker.get_root(r_state);
        let cur_roots = worker.get_root(r_roots);
        worker.pop_roots_to(mark);

        let (sh, sp) = value_to_parts(cur_state);
        let (rh, rp) = value_to_parts(cur_roots);
        let (reth, retp) = value_to_parts(hook_ret);
        step = HookStepOut::ZERO;
        status =
            unsafe { baml_rt_driver_resume(worker, sh, sp, rh, rp, reth, retp, &raw mut step) };
    }
    step.state_or_result
}

unsafe fn cli_format_value(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    val: Value,
) -> Option<String> {
    let res = unsafe {
        run_driver_in_cli(scheduler, worker, |w, step| {
            let (vh, vp) = value_to_parts(val);
            baml_rt_value_to_string_start(w, vh, vp, step)
        })
    };
    if worker.has_exception() {
        return None;
    }
    unsafe { read_str(res) }.map(str::to_owned)
}

unsafe fn cli_parse_json_str(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let val = unsafe {
        run_driver_in_cli(scheduler, worker, |w, step| {
            start_json_parse_from_str(w, raw, ty, JsonReadOpts::default(), step)
        })
    };
    if let Some((exc, _)) = worker.take_exception() {
        let msg = unsafe { cli_format_value(scheduler, worker, exc) }.unwrap_or_else(|| {
            let _ = worker.take_exception();
            "JSON parse failed".to_string()
        });
        return Err(msg);
    }
    Ok(val)
}

unsafe fn cli_parse_json_node(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    node: &serde_json::Value,
    ty: *const TypeObject,
) -> Result<Value, String> {
    let val = unsafe {
        run_driver_in_cli(scheduler, worker, |w, step| {
            start_json_parse_from_node(w, node.clone(), ty, JsonReadOpts::default(), step)
        })
    };
    if let Some((exc, _)) = worker.take_exception() {
        let msg = unsafe { cli_format_value(scheduler, worker, exc) }.unwrap_or_else(|| {
            let _ = worker.take_exception();
            "JSON parse failed".to_string()
        });
        return Err(msg);
    }
    Ok(val)
}

/// Executes a packed BAML CLI invocation with explicit arguments and I/O writers.
///
/// Exit codes:
/// - `0`: success (or `--help`)
/// - `1`: runtime / initialization exception thrown by BAML code
/// - `2`: CLI usage / argument parsing error
#[allow(clippy::too_many_arguments)]
pub unsafe fn run_packed_cli(
    args: &[String],
    export_table: *const ExportTable,
    pack_dispatch: *const PackDispatch,
    stack_maps: *const usize,
    unwind_table: *const UnwindTable,
    init_fn: Option<ProgramInitFn>,
    global_count: usize,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    if export_table.is_null() || pack_dispatch.is_null() {
        let _ = writeln!(stderr, "error: missing export or pack dispatch table");
        return 2;
    }

    let table = unsafe { &*export_table };
    if table.version != EXPORT_TABLE_VERSION {
        let _ = writeln!(
            stderr,
            "error: unsupported export table version {} (expected {EXPORT_TABLE_VERSION})",
            table.version
        );
        return 2;
    }

    // Register a default fallback symbol resolver only after validating inputs
    // and only if the host hasn't already installed its own policy (never hijack
    // host signal dispositions from the embeddable `run_packed_cli` API).
    #[cfg(unix)]
    crash_signal_handler::register_symbol_resolver_once();

    let maps = unsafe { StackMaps::decode(stack_maps) };
    let worker = OSWorker::new_standalone(global_count, maps, unwind_table);
    worker.runtime().set_argv(args.to_vec());
    #[cfg(not(target_arch = "wasm32"))]
    let telemetry = {
        use crate::telemetry_session::{
            NativeTelemetryOptions, NativeTelemetrySession, TelemetryStartError,
        };

        let root = std::env::var_os("BAML_NATIVE_TELEMETRY_ROOT").map(std::path::PathBuf::from);
        let dispatch = unsafe { &*pack_dispatch };
        let artifact = (dispatch.telemetry_len != 0).then(|| unsafe {
            std::slice::from_raw_parts(
                dispatch.telemetry_ptr.get(),
                usize_from_u64(dispatch.telemetry_len),
            )
        });
        let app_version = (dispatch.app_version_len != 0).then(|| unsafe {
            raw_str(
                dispatch.app_version_ptr.get(),
                usize_from_u64(dispatch.app_version_len),
            )
        });
        match NativeTelemetrySession::start(
            worker.runtime(),
            NativeTelemetryOptions {
                recording_root: root.as_deref(),
                artifact,
                app_version,
                context_json: None,
            },
        ) {
            Ok((telemetry, warning)) => {
                if let Some(warning) = warning {
                    let _ = writeln!(stderr, "Warning: telemetry recording failed: {warning}");
                }
                telemetry
            }
            Err(error) => {
                let _ = writeln!(stderr, "error: {error}");
                return if matches!(error, TelemetryStartError::Context(_)) {
                    2
                } else {
                    1
                };
            }
        }
    };
    let scheduler = Scheduler::new(Arc::clone(worker.runtime()));
    let mut session = CliSession {
        scheduler: Some(scheduler),
        worker,
        outcome: TraceOutcome::Error,
        #[cfg(not(target_arch = "wasm32"))]
        telemetry,
    };
    let worker = &mut session.worker;
    let scheduler = session.scheduler.as_ref().expect("scheduler installed");
    let exit = unsafe {
        run_cli_session(
            args,
            table,
            pack_dispatch,
            init_fn,
            worker,
            scheduler,
            stdout,
            stderr,
        )
    };
    session.outcome = if exit == 0 {
        TraceOutcome::Return
    } else {
        TraceOutcome::Error
    };
    exit
}

#[allow(clippy::too_many_arguments)]
unsafe fn run_cli_session(
    args: &[String],
    table: &ExportTable,
    pack_dispatch: *const PackDispatch,
    init_fn: Option<ProgramInitFn>,
    worker: &mut Box<OSWorker>,
    scheduler: &Arc<Scheduler>,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    // 1. Run global package `$init` routine inside a real `BexTask` through the
    // per-`Runtime` once-guard (so `$init` can freely `spawn`, `await`, `sleep`,
    // suspend on async I/O, and migrate across `OSWorker`s, and initialized globals
    // are ready for any custom `FromJson` hooks invoked during CLI argument parsing).
    if let Some(init) = init_fn {
        unsafe { scheduler.run_program_init_once(worker, init) };
        if let Some((exc, ctx)) = worker.take_exception() {
            if let Some(code) = extract_exit_code(worker, exc) {
                return code;
            }
            unsafe {
                report_exception(scheduler, worker, "initialization failed", exc, ctx, stderr);
            }
            if worker.heap().has_cleanup_activity() {
                scheduler.drain_all_finalizers_for_exit(worker);
            }
            return 1;
        }
    }

    let dispatch = unsafe { &*pack_dispatch };
    let prog_name = unsafe {
        let n = raw_str(
            dispatch.program_name_ptr.get(),
            usize_from_u64(dispatch.program_name_len),
        );
        if n.is_empty() {
            args.first().map_or("baml-app", String::as_str)
        } else {
            n
        }
    };

    let targets = if dispatch.target_count == 0 || dispatch.targets_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(
                dispatch.targets_ptr.get(),
                usize_from_u64(dispatch.target_count),
            )
        }
    };
    let funcs = if table.func_count == 0 || table.funcs_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(table.funcs_ptr.get(), usize_from_u64(table.func_count))
        }
    };

    // 2. Resolve dispatch mode -> selected ExportedFunc, optional subcommand name, and remaining argv.
    let (func, subcmd_label, func_args): (&ExportedFunc, Option<&str>, &[String]) = match dispatch
        .mode
    {
        PACK_MODE_LIBRARY => {
            let Some(name) = args.get(1) else {
                let _ = writeln!(
                    stderr,
                    "error: `{prog_name}` requires an exported function name"
                );
                return 2;
            };
            let Some(func) = funcs.iter().find(|func| unsafe {
                raw_str(func.name_ptr.get(), usize_from_u64(func.name_len)) == name
            }) else {
                let _ = writeln!(stderr, "error: unknown exported function `{name}`");
                return 2;
            };
            (func, Some(name.as_str()), args.get(2..).unwrap_or(&[]))
        }
        PACK_MODE_SINGLE => {
            let Some(target) = targets.first() else {
                let _ = writeln!(
                    stderr,
                    "error: `{prog_name}` has no configured entry target"
                );
                return 2;
            };
            let Some(func) = funcs.get(usize_from_u64(target.func_index)) else {
                let _ = writeln!(
                    stderr,
                    "error: invalid entry function index {}",
                    target.func_index
                );
                return 2;
            };
            let rest = args.get(1..).unwrap_or(&[]);
            (func, None, rest)
        }
        PACK_MODE_SUBCOMMANDS => {
            let Some(sub) = args.get(1) else {
                unsafe { print_program_usage(prog_name, targets, funcs, stdout) };
                return 0;
            };
            if sub == "--help" || sub == "-h" {
                unsafe { print_program_usage(prog_name, targets, funcs, stdout) };
                return 0;
            }
            let matched = targets.iter().find(|t| {
                let name =
                    unsafe { raw_str(t.subcommand_ptr.get(), usize_from_u64(t.subcommand_len)) };
                name == sub
            });
            let Some(target) = matched else {
                let _ = writeln!(stderr, "error: unknown subcommand `{sub}`");
                unsafe { print_program_usage(prog_name, targets, funcs, stderr) };
                return 2;
            };
            let Some(func) = funcs.get(usize_from_u64(target.func_index)) else {
                let _ = writeln!(
                    stderr,
                    "error: invalid function index {}",
                    target.func_index
                );
                return 2;
            };
            let sub_name = unsafe {
                raw_str(
                    target.subcommand_ptr.get(),
                    usize_from_u64(target.subcommand_len),
                )
            };
            let rest = args.get(2..).unwrap_or(&[]);
            (func, Some(sub_name), rest)
        }
        other => {
            let _ = writeln!(stderr, "error: unsupported pack dispatch mode `{other}`");
            return 2;
        }
    };

    // 3. Parse CLI flags + optional `--json-args`.
    let params = if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(func.params_ptr.get(), usize_from_u64(func.param_count))
        }
    };

    let mark = worker.root_mark();
    let parsed_indices = match unsafe { parse_cli_arguments(scheduler, worker, params, func_args) }
    {
        Ok(CliParseOutcome::HelpRequested) => {
            worker.pop_roots_to(mark);
            unsafe { print_func_usage(prog_name, subcmd_label, func, stdout) };
            return 0;
        }
        Ok(CliParseOutcome::Args(indices)) => indices,
        Err(msg) => {
            worker.pop_roots_to(mark);
            let _ = writeln!(stderr, "error: {msg}");
            return 2;
        }
    };

    // Materialize contiguous `call_args` buffer and register EVERY non-OMITTED slot
    // as an external Value root so Cheney GC updates `call_args` in place.
    let mut call_args: Vec<Value> = parsed_indices
        .iter()
        .map(|slot| match slot {
            Some(idx) => worker.get_root(*idx),
            None => Value::OMITTED,
        })
        .collect();
    worker.pop_roots_to(mark);

    let ext_mark = worker.external_root_mark();
    let args_len = call_args.len();
    let base = call_args.as_mut_ptr();
    for i in 0..args_len {
        let slot_ptr = unsafe { base.add(i) };
        if unsafe { !(*slot_ptr).is_omitted() } {
            unsafe { worker.push_external_value_root(slot_ptr) };
        }
    }

    let args_ptr = base.cast_const();
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    let out = unsafe {
        scheduler.run_root_task_with_init(
            worker,
            init_fn,
            func.trampoline.get(),
            args_ptr,
            args_len,
        )
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let out = {
        let prev_direct_tid = worker.replace_direct_task_id(0);
        let mut out_val = Value::NULL;
        let w_ptr = ptr::from_mut(worker.as_mut()).cast::<c_void>();
        unsafe { (func.trampoline)(w_ptr, args_ptr, args_len, &raw mut out_val, ptr::null(), 0) };
        worker.replace_direct_task_id(prev_direct_tid);
        out_val
    };
    worker.pop_external_roots_to(ext_mark);
    drop(call_args);

    // 4. Check for uncaught exceptions or format and write return value to stdout.
    let exit_code = if let Some((exc, ctx)) = worker.take_exception() {
        if let Some(code) = extract_exit_code(worker, exc) {
            code
        } else {
            unsafe {
                report_exception(scheduler, worker, "uncaught exception", exc, ctx, stderr);
            }
            let _ = stderr.flush();
            1
        }
    } else if let Err(err) =
        unsafe { write_return_value(scheduler, worker, out, func.return_ty.get(), stdout) }
    {
        let _ = writeln!(stderr, "error: failed to format return value: {err}");
        let _ = stderr.flush();
        1
    } else {
        let _ = stdout.flush();
        0
    };

    // 5. Force final Major GC and drain all remaining non-`CLEANED_UP` instances
    //    on the live scheduler within one bounded shutdown timeout (`NB-49`).
    if worker.heap().has_cleanup_activity() {
        scheduler.drain_all_finalizers_for_exit(worker);
    }

    exit_code
}

enum CliParseOutcome {
    HelpRequested,
    Args(Vec<Option<usize>>),
}

fn is_bool_or_optional_bool_ty(ty: &RealizedTy<TypeHead>) -> bool {
    match ty {
        RealizedTy::Bool => true,
        RealizedTy::Union(members) => {
            let non_null: Vec<&RealizedTy<TypeHead>> =
                members.iter().filter(|m| !m.is_null()).collect();
            non_null.len() == 1 && is_bool_or_optional_bool_ty(non_null[0])
        }
        _ => false,
    }
}

unsafe fn is_bool_or_optional_bool(ty: *const TypeObject) -> bool {
    if ty.is_null() {
        return false;
    }
    is_bool_or_optional_bool_ty(unsafe { &(*ty).ty })
}

unsafe fn parse_cli_arguments(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    params: &[ExportedParam],
    raw_args: &[String],
) -> Result<CliParseOutcome, String> {
    // Parameterless targets own their argv, including --help and --json-args.
    if params.is_empty() {
        return Ok(CliParseOutcome::Args(Vec::new()));
    }

    let mut name_to_idx: HashMap<&str, usize> = HashMap::with_capacity(params.len());
    for (i, p) in params.iter().enumerate() {
        let name = unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) };
        name_to_idx.insert(name, i);
    }

    let mut json_args_raw: Option<String> = None;
    let mut flag_values: HashMap<usize, String> = HashMap::new();

    let mut i = 0;
    while i < raw_args.len() {
        let arg = &raw_args[i];
        if arg == "--help" || arg == "-h" {
            return Ok(CliParseOutcome::HelpRequested);
        }
        if arg == "--json-args" {
            if json_args_raw.is_some() {
                return Err("duplicate `--json-args` option".to_string());
            }
            let val = raw_args
                .get(i + 1)
                .ok_or_else(|| "missing JSON payload after `--json-args`".to_string())?;
            if val.starts_with("--") {
                return Err("missing JSON payload after `--json-args`".to_string());
            }
            json_args_raw = Some(val.clone());
            i += 2;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--json-args=") {
            if json_args_raw.is_some() {
                return Err("duplicate `--json-args` option".to_string());
            }
            json_args_raw = Some(rest.to_string());
            i += 1;
            continue;
        }
        if let Some(flag_body) = arg.strip_prefix("--") {
            if let Some((flag_name, flag_val)) = flag_body.split_once('=') {
                let Some(&p_idx) = name_to_idx.get(flag_name) else {
                    return Err(format!("unknown argument `--{flag_name}`"));
                };
                if flag_values.insert(p_idx, flag_val.to_string()).is_some() {
                    return Err(format!("duplicate argument `--{flag_name}`"));
                }
                i += 1;
                continue;
            }
            let Some(&p_idx) = name_to_idx.get(flag_body) else {
                return Err(format!("unknown argument `--{flag_body}`"));
            };
            let is_bool = unsafe { is_bool_or_optional_bool(params[p_idx].ty.get()) };
            let next = raw_args.get(i + 1);
            let next_is_missing_or_long_flag = next.is_none_or(|n| n.starts_with("--"));
            if is_bool && next_is_missing_or_long_flag {
                if flag_values.insert(p_idx, "true".to_string()).is_some() {
                    return Err(format!("duplicate argument `--{flag_body}`"));
                }
                i += 1;
            } else {
                let Some(val) = next else {
                    return Err(format!("missing value for `--{flag_body}`"));
                };
                if val.starts_with("--") {
                    return Err(format!("missing value for `--{flag_body}`"));
                }
                if flag_values.insert(p_idx, val.clone()).is_some() {
                    return Err(format!("duplicate argument `--{flag_body}`"));
                }
                i += 2;
            }
            continue;
        }
        return Err(format!("unexpected positional argument `{arg}`"));
    }

    let json_obj: Option<serde_json::Map<String, serde_json::Value>> = match json_args_raw {
        Some(raw) => {
            let parsed: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|e| format!("invalid `--json-args` JSON: {e}"))?;
            let serde_json::Value::Object(map) = parsed else {
                return Err("`--json-args` must be a JSON object".to_string());
            };
            for k in map.keys() {
                if !name_to_idx.contains_key(k.as_str()) {
                    return Err(format!("unknown parameter `{k}` in `--json-args`"));
                }
            }
            Some(map)
        }
        None => None,
    };

    let mut root_indices = Vec::with_capacity(params.len());
    for (idx, param) in params.iter().enumerate() {
        let name = unsafe { raw_str(param.name_ptr.get(), usize_from_u64(param.name_len)) };
        let val = if let Some(raw_val) = flag_values.get(&idx) {
            Some(
                unsafe { parse_cli_scalar_or_json(scheduler, worker, raw_val, param.ty.get()) }
                    .map_err(|e| format!("invalid value for `--{name}`: {e}"))?,
            )
        } else if let Some(node) = json_obj.as_ref().and_then(|m| m.get(name)) {
            Some(
                unsafe { cli_parse_json_node(scheduler, worker, node, param.ty.get()) }
                    .map_err(|e| format!("invalid value for parameter `{name}`: {e}"))?,
            )
        } else if param.has_default != 0 {
            None
        } else {
            return Err(format!("missing required parameter `--{name}`"));
        };
        let slot = val.map(|v| worker.push_root(v));
        root_indices.push(slot);
    }

    Ok(CliParseOutcome::Args(root_indices))
}

unsafe fn parse_cli_scalar_or_json_ty(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    raw: &str,
    ty: &RealizedTy<TypeHead>,
    outer_ty_obj: *const TypeObject,
) -> Result<Value, String> {
    match ty {
        RealizedTy::String => Ok(worker.alloc_string_val(raw)),
        RealizedTy::Null => {
            if raw == "null" {
                Ok(Value::NULL)
            } else {
                Err(format!("expected `null`, got `{raw}`"))
            }
        }
        RealizedTy::Bool => match raw {
            "true" | "1" => Ok(Value::boolean(true)),
            "false" | "0" => Ok(Value::boolean(false)),
            _ => Err(format!("expected `true` or `false`, got `{raw}`")),
        },
        RealizedTy::Int => raw
            .parse::<i64>()
            .map(Value::int)
            .map_err(|e| format!("expected integer: {e}")),
        RealizedTy::Float => raw
            .parse::<f64>()
            .map(Value::float)
            .map_err(|e| format!("expected float: {e}")),
        RealizedTy::Literal(Literal::String(expected), _) => {
            if raw == expected {
                return Ok(worker.alloc_string_val(raw));
            }
            unsafe { cli_parse_json_str(scheduler, worker, raw, outer_ty_obj) }
        }
        RealizedTy::Enum(head) => {
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            if let Ok(v) = unsafe { parse_enum_variant_str(en, raw, false) } {
                return Ok(v);
            }
            unsafe { cli_parse_json_str(scheduler, worker, raw, outer_ty_obj) }
        }
        RealizedTy::Union(members) => {
            let has_null = members.iter().any(RealizedTy::is_null);
            if has_null && raw == "null" {
                return Ok(Value::NULL);
            }
            if !outer_ty_obj.is_null()
                && let Ok(v) = unsafe { cli_parse_json_str(scheduler, worker, raw, outer_ty_obj) }
            {
                return Ok(v);
            }
            let _ = worker.take_exception();
            for member in members {
                if member.is_null() {
                    continue;
                }
                // Interned, so every type object a value can name lives until the
                // heap drops (`WorkerRuntimeHeader::type_template_cache` and `virtual_cache`
                // rely on it).
                let member_obj = worker
                    .alloc_type(None, member.clone())
                    .addr()
                    .as_ptr()
                    .cast::<TypeObject>()
                    .cast_const();
                if let Ok(v) = unsafe {
                    parse_cli_scalar_or_json_ty(scheduler, worker, raw, member, member_obj)
                } {
                    return Ok(v);
                }
                let _ = worker.take_exception();
            }
            Err(format!("value `{raw}` did not match any union variant"))
        }
        _ => unsafe { cli_parse_json_str(scheduler, worker, raw, outer_ty_obj) },
    }
}

unsafe fn parse_cli_scalar_or_json(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    if ty.is_null() {
        return Ok(worker.alloc_string_val(raw));
    }
    unsafe { parse_cli_scalar_or_json_ty(scheduler, worker, raw, &(*ty).ty, ty) }
}

unsafe fn write_return_value(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    val: Value,
    return_ty: *const TypeObject,
    stdout: &mut dyn Write,
) -> Result<(), String> {
    if val.is_null() {
        return Ok(());
    }
    let is_plain_scalar = val.as_boolean().is_some()
        || val.as_int().is_some()
        || val.as_float().is_some()
        || matches!(
            unsafe { value_layout(val) },
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
        );
    if is_plain_scalar {
        let text = unsafe { format_value_to_string(worker, val) }
            .ok_or_else(|| "failed to format scalar".to_string())?;
        writeln!(stdout, "{text}").map_err(|e| e.to_string())
    } else {
        let _ = return_ty;
        let res = unsafe {
            run_driver_in_cli(scheduler, worker, |w, step| {
                let (vh, vp) = value_to_parts(val);
                let (ih, ip) = value_to_parts(Value::int(0));
                baml_rt_json_stringify_start(w, vh, vp, 0, ih, ip, 0, step)
            })
        };
        if let Some((exc, _)) = worker.take_exception() {
            let msg = unsafe { cli_format_value(scheduler, worker, exc) }.unwrap_or_else(|| {
                let _ = worker.take_exception();
                "JSON serialization failed".to_string()
            });
            return Err(msg);
        }
        let json = unsafe { read_str(res) }
            .ok_or_else(|| "JSON stringify returned non-string".to_string())?;
        writeln!(stdout, "{json}").map_err(|e| e.to_string())
    }
}

/// If `exc` is an instance of `baml.panics.Exit`, returns its `code` field (`NB-28`).
fn extract_exit_code(worker: &OSWorker, exc: Value) -> Option<i32> {
    let exit_cls = worker.runtime().well_known_class(WellKnownClass::Exit)?;
    if unsafe { value_layout(exc) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let obj = exc.as_ptr()?;
    let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
    if *inst.class() != exit_cls {
        return None;
    }
    let cls_ref = unsafe { exit_cls.as_ref() };
    if *cls_ref.field_count() < 1 {
        return Some(0);
    }
    let base = usize::from(*cls_ref.type_args());
    let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(exc)) };
    let code = unsafe { (*slots.add(base)).get_relaxed() }
        .as_int()
        .unwrap_or(0);
    #[allow(clippy::cast_possible_truncation)]
    Some(code as i32)
}

/// Formats a synthetic (no-`ToString`-hook) `baml.errors.Context` chain,
/// printing each link's `stack_trace` and any superseded `cause` errors so
/// chained exceptions are never dropped on `--no-stdlib` or fallback paths.
unsafe fn report_synthetic_context_chain(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    ctx_root: usize,
    top_msg: &str,
    stderr: &mut dyn Write,
) {
    let mark = worker.root_mark();
    let mut links: Vec<(usize, usize)> = Vec::new();
    let mut cur = worker.get_root(ctx_root);
    while !cur.is_null() && links.len() < 32 {
        let err = unsafe { read_inst_slot(cur, 0) }.unwrap_or(Value::NULL);
        let trace = unsafe { read_inst_slot(cur, 1) }.unwrap_or(Value::NULL);
        let cause = unsafe { read_inst_slot(cur, 2) }.unwrap_or(Value::NULL);
        links.push((worker.push_root(err), worker.push_root(trace)));
        cur = cause;
    }

    // Print outermost (original) cause first, down to the top-level context.
    // When there is no cause chain (`total == 1`), `report_exception` already printed
    // the top error headline so emit only the traceback. When chained (`total > 1`),
    // print `top_msg` after the final chain banner so the banner is never dangling.
    let total = links.len();
    for (idx, &(r_err, r_trace)) in links.iter().rev().enumerate() {
        let is_top = idx + 1 == total;
        let tb = unsafe { format_stack_trace_value(worker.get_root(r_trace)) };
        if !tb.is_empty() {
            let _ = writeln!(stderr, "{tb}");
        }
        if is_top {
            if total > 1 {
                let _ = writeln!(stderr, "{top_msg}");
            }
        } else {
            let cause_err = worker.get_root(r_err);
            let cause_msg =
                if let Some(s) = unsafe { cli_format_value(scheduler, worker, cause_err) } {
                    s
                } else {
                    let _ = worker.take_exception();
                    "<unprintable exception>".to_string()
                };
            let _ = writeln!(stderr, "{cause_msg}");
            let _ = writeln!(
                stderr,
                "\nDuring handling of the above error, another error occurred:\n"
            );
        }
    }

    worker.pop_roots_to(mark);
}

unsafe fn report_exception(
    scheduler: &Arc<Scheduler>,
    worker: &mut OSWorker,
    label: &str,
    exc: Value,
    ctx: Value,
    stderr: &mut dyn Write,
) {
    let mark = worker.root_mark();
    let r_exc = worker.push_root(exc);
    let r_ctx = worker.push_root(ctx);

    let cur_exc = worker.get_root(r_exc);
    let msg = if let Some(s) = unsafe { cli_format_value(scheduler, worker, cur_exc) } {
        s
    } else {
        let _ = worker.take_exception();
        "<unprintable exception>".to_string()
    };
    let _ = writeln!(stderr, "error ({label}): {msg}");

    let cur_ctx = worker.get_root(r_ctx);
    if !cur_ctx.is_null() {
        let formatted_ctx = unsafe { cli_format_value(scheduler, worker, cur_ctx) };
        if let Some(ctx_str) = formatted_ctx {
            let trimmed = ctx_str.trim();
            if trimmed.starts_with("Context {") {
                // Synthetic `Context` (e.g. `--no-stdlib` binary without `Context.to_string()`
                // hook): format its `stack_trace` and any `cause` chain directly.
                unsafe { report_synthetic_context_chain(scheduler, worker, r_ctx, &msg, stderr) };
            } else if !trimmed.is_empty() && trimmed != msg.trim() {
                for line in trimmed.lines() {
                    let _ = writeln!(stderr, "{line}");
                }
            }
        } else {
            let _ = worker.take_exception();
            // Fallback: still emit stack trace and cause chain even if `Context.to_string()` threw.
            unsafe { report_synthetic_context_chain(scheduler, worker, r_ctx, &msg, stderr) };
        }
    }

    worker.pop_roots_to(mark);
}

unsafe fn print_program_usage(
    prog_name: &str,
    targets: &[PackTarget],
    funcs: &[ExportedFunc],
    out: &mut dyn Write,
) {
    let _ = writeln!(out, "Usage: {prog_name} <subcommand> [OPTIONS]");
    let _ = writeln!(out, "\nSubcommands:");
    for t in targets {
        let sub = unsafe { raw_str(t.subcommand_ptr.get(), usize_from_u64(t.subcommand_len)) };
        let doc = funcs
            .get(usize_from_u64(t.func_index))
            .map_or("", |f| unsafe {
                raw_str(f.doc_ptr.get(), usize_from_u64(f.doc_len))
            });
        if doc.is_empty() {
            let _ = writeln!(out, "  {sub}");
        } else {
            let _ = writeln!(out, "  {sub:<20} {doc}");
        }
    }
    let _ = writeln!(
        out,
        "\nRun `{prog_name} <subcommand> --help` for parameter details."
    );
}

unsafe fn print_func_usage(
    prog_name: &str,
    subcommand: Option<&str>,
    func: &ExportedFunc,
    out: &mut dyn Write,
) {
    let fname = unsafe { raw_str(func.name_ptr.get(), usize_from_u64(func.name_len)) };
    let doc = unsafe { raw_str(func.doc_ptr.get(), usize_from_u64(func.doc_len)) };
    if let Some(sub) = subcommand {
        let _ = writeln!(
            out,
            "Usage: {prog_name} {sub} [OPTIONS]  (function: {fname})"
        );
    } else {
        let _ = writeln!(out, "Usage: {prog_name} [OPTIONS]  (function: {fname})");
    }
    if !doc.is_empty() {
        let _ = writeln!(out, "\n{doc}");
    }
    let params = if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(func.params_ptr.get(), usize_from_u64(func.param_count))
        }
    };
    if !params.is_empty() {
        let _ = writeln!(out, "\nOptions:");
        for p in params {
            let pname = unsafe { raw_str(p.name_ptr.get(), usize_from_u64(p.name_len)) };
            let ty_desc = unsafe { describe_type(p.ty.get()) };
            let opt = if p.has_default != 0 {
                " [default]"
            } else {
                " (required)"
            };
            let _ = writeln!(out, "  --{pname} <{ty_desc}>{opt}");
        }
    }
    let _ = writeln!(
        out,
        "  --json-args <JSON>   Pass all parameters as a JSON object"
    );
    let _ = writeln!(out, "  -h, --help           Show this help message");
}

unsafe fn describe_type(ty: *const TypeObject) -> &'static str {
    if ty.is_null() {
        return "any";
    }
    match unsafe { &(*ty).ty } {
        RealizedTy::Null => "null",
        RealizedTy::Bool => "bool",
        RealizedTy::Int => "int",
        RealizedTy::Float => "float",
        RealizedTy::String => "string",
        RealizedTy::Uint8Array => "uint8array",
        RealizedTy::Bigint => "bigint",
        RealizedTy::Class(..) => "json-object",
        RealizedTy::Enum(..) | RealizedTy::EnumVariant(..) => "enum",
        RealizedTy::Interface(..) => "interface",
        RealizedTy::List(..) => "json-array",
        RealizedTy::Map { .. } => "json-map",
        RealizedTy::Tuple(..) => "json-tuple",
        RealizedTy::Union(members) => {
            if members.len() == 2 && members.iter().any(RealizedTy::is_null) {
                "optional"
            } else {
                "union"
            }
        }
        RealizedTy::Literal(..) => "literal",
        RealizedTy::Function { .. } => "function",
        RealizedTy::Future(..) => "future",
        RealizedTy::Unknown => "json",
        RealizedTy::Never => "never",
        RealizedTy::Type => "type",
        RealizedTy::Resource | RealizedTy::PromptAst | RealizedTy::TypeAlias(..) => "json",
    }
}

/// Async-signal-safe fatal crash diagnostic handler (`SIGSEGV`, `SIGBUS`,
/// `SIGILL`, `SIGFPE`, `SIGTRAP`) with a 64 KiB `sigaltstack`, architecture
/// register dumps (macOS/Linux arm64 & `x86_64`), `fault_addr` / Cranelift trap
/// hints, and symbolicated frame-pointer stack backtraces (`NB-45`).
#[cfg(unix)]
mod crash_signal_handler {
    use std::{
        collections::HashMap,
        ffi::{CStr, c_void},
        mem, ptr,
        sync::{
            Once, OnceLock, RwLock,
            atomic::{AtomicI32, AtomicUsize, Ordering},
        },
    };

    const ALT_STACK_SIZE: usize = 256 * 1024;
    const MAX_BACKTRACE_FRAMES: usize = 32;
    const MAX_FRAME_STEP: usize = 16 * 1024 * 1024;

    /// Serializes concurrent fatal signals across threads so a second crashing
    /// worker cannot kill the process mid-backtrace, while immediately exiting
    /// if the *same* thread faults recursively inside the crash handler itself.
    static CRASH_OWNER_THREAD: AtomicUsize = AtomicUsize::new(0);
    /// Original signal number claimed by `CRASH_OWNER_THREAD`, preserved so a
    /// secondary fault during unwinding still exits with the original signal.
    static CRASH_OWNER_SIG: AtomicI32 = AtomicI32::new(0);

    #[inline]
    fn current_thread_token() -> usize {
        // `pthread_self()` is a non-zero pointer/integer handle on all Unix platforms
        // and is async-signal-safe.
        #[allow(clippy::cast_possible_truncation)]
        let raw = unsafe { libc::pthread_self() as usize };
        if raw == 0 { 1 } else { raw }
    }

    #[repr(C, align(16))]
    struct AltStackBuf([u8; ALT_STACK_SIZE]);
    static mut ALT_STACK_MEM: AltStackBuf = AltStackBuf([0; ALT_STACK_SIZE]);

    #[inline]
    unsafe fn siginfo_fault_addr(info: *mut libc::siginfo_t) -> usize {
        if info.is_null() {
            return 0;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            unsafe { (*info).si_addr() as usize }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            unsafe { (*info).si_addr as usize }
        }
    }

    #[inline]
    unsafe fn siginfo_code(info: *mut libc::siginfo_t) -> libc::c_int {
        if info.is_null() {
            return 0;
        }
        unsafe { (*info).si_code }
    }

    #[inline]
    fn push_bytes(buf: &mut [u8], pos: &mut usize, bytes: &[u8]) {
        let n = bytes.len().min(buf.len().saturating_sub(*pos));
        buf[*pos..*pos + n].copy_from_slice(&bytes[..n]);
        *pos += n;
    }

    #[inline]
    fn push_u64_dec(buf: &mut [u8], pos: &mut usize, mut val: u64) {
        let mut dec = [0u8; 20];
        let mut d = 0usize;
        loop {
            #[allow(clippy::cast_possible_truncation)]
            {
                dec[d] = b'0' + (val % 10) as u8;
            }
            d += 1;
            val /= 10;
            if val == 0 {
                break;
            }
        }
        while d > 0 {
            d -= 1;
            push_bytes(buf, pos, &[dec[d]]);
        }
    }

    #[inline]
    fn push_hex(buf: &mut [u8], pos: &mut usize, val: usize) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for shift in (0..mem::size_of::<usize>() * 2).rev() {
            push_bytes(buf, pos, &[HEX[(val >> (shift * 4)) & 0xF]]);
        }
    }

    #[inline]
    fn push_hex_compact(buf: &mut [u8], pos: &mut usize, val: usize) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        if val == 0 {
            push_bytes(buf, pos, b"0");
            return;
        }
        let mut started = false;
        for shift in (0..mem::size_of::<usize>() * 2).rev() {
            let nib = (val >> (shift * 4)) & 0xF;
            if nib != 0 || started {
                started = true;
                push_bytes(buf, pos, &[HEX[nib]]);
            }
        }
    }

    fn signal_name(sig: libc::c_int) -> &'static [u8] {
        match sig {
            libc::SIGSEGV => b"SIGSEGV",
            libc::SIGBUS => b"SIGBUS",
            libc::SIGILL => b"SIGILL",
            libc::SIGFPE => b"SIGFPE",
            libc::SIGTRAP => b"SIGTRAP",
            _ => b"UNKNOWN",
        }
    }

    fn si_code_name(sig: libc::c_int, code: libc::c_int) -> Option<&'static [u8]> {
        #[cfg(target_os = "macos")]
        {
            // From macOS `<sys/signal.h>` (not all re-exported by `libc`).
            match sig {
                libc::SIGSEGV => match code {
                    1 => Some(b"SEGV_MAPERR"),
                    2 => Some(b"SEGV_ACCERR"),
                    _ => None,
                },
                libc::SIGBUS => match code {
                    1 => Some(b"BUS_ADRALN"),
                    2 => Some(b"BUS_ADRERR"),
                    3 => Some(b"BUS_OBJERR"),
                    _ => None,
                },
                libc::SIGILL => match code {
                    1 => Some(b"ILL_ILLOPC"),
                    2 => Some(b"ILL_ILLTRP"),
                    3 => Some(b"ILL_PRVOPC"),
                    4 => Some(b"ILL_ILLOPN"),
                    _ => None,
                },
                libc::SIGFPE => match code {
                    7 => Some(b"FPE_INTDIV"),
                    8 => Some(b"FPE_INTOVF"),
                    _ => None,
                },
                libc::SIGTRAP => match code {
                    1 => Some(b"TRAP_BRKPT"),
                    2 => Some(b"TRAP_TRACE"),
                    _ => None,
                },
                _ => None,
            }
        }
        #[cfg(target_os = "linux")]
        {
            // From Linux `<asm-generic/siginfo.h>` (not all re-exported by `libc` on gnu/musl).
            match sig {
                libc::SIGSEGV => match code {
                    1 => Some(b"SEGV_MAPERR"),
                    2 => Some(b"SEGV_ACCERR"),
                    _ => None,
                },
                libc::SIGBUS => match code {
                    1 => Some(b"BUS_ADRALN"),
                    2 => Some(b"BUS_ADRERR"),
                    3 => Some(b"BUS_OBJERR"),
                    _ => None,
                },
                libc::SIGILL => match code {
                    1 => Some(b"ILL_ILLOPC"),
                    2 => Some(b"ILL_ILLOPN"),
                    3 => Some(b"ILL_ILLADR"),
                    4 => Some(b"ILL_ILLTRP"),
                    5 => Some(b"ILL_PRVOPC"),
                    _ => None,
                },
                libc::SIGFPE => match code {
                    1 => Some(b"FPE_INTDIV"),
                    2 => Some(b"FPE_INTOVF"),
                    _ => None,
                },
                libc::SIGTRAP => match code {
                    1 => Some(b"TRAP_BRKPT"),
                    2 => Some(b"TRAP_TRACE"),
                    _ => None,
                },
                _ => None,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (sig, code);
            None
        }
    }

    /// Demangles a compiled BAML symbol name such as
    /// `___baml_fn_421__baml_mir_linker__MirLinker__link` or
    /// `__baml_fn_421_lam_0__baml_mir_linker__link` into a readable BAML name
    /// (`baml_mir_linker::MirLinker::link` / `...#lambda_0`), writing directly
    /// into a caller-provided buffer with zero heap allocation.
    pub(super) fn demangle_baml_symbol_into(raw: &[u8], out: &mut [u8], pos: &mut usize) {
        // Strip single leading Mach-O underscore if present before `__baml_`.
        let s = if raw.starts_with(b"___baml_") {
            &raw[1..]
        } else {
            raw
        };

        let Some(after_prefix) = s.strip_prefix(b"__baml_fn_") else {
            // Non-`__baml_fn_` symbol (trampoline, anchor, Rust/C runtime): `dladdr`
            // already strips the Mach-O leading `_` on Apple targets, so emit `s` as-is.
            push_bytes(out, pos, s);
            return;
        };

        // Parse `<digits>` FuncId.
        let mut i = 0usize;
        while i < after_prefix.len() && after_prefix[i].is_ascii_digit() {
            i += 1;
        }
        if i == 0 {
            push_bytes(out, pos, s);
            return;
        }
        let rest = &after_prefix[i..];

        // Optional `_value` or `_lam_<digits...>` tag before `__<readable_name>`.
        let (kind_tag, name_part): (&[u8], Option<&[u8]>) =
            if let Some(after_val) = rest.strip_prefix(b"_value__") {
                (b" (value)", Some(after_val))
            } else if let Some(after_lam) = rest.strip_prefix(b"_lam_") {
                // Find `__` separator after lambda path digits/underscores.
                let mut split = None;
                let mut j = 0usize;
                while j + 1 < after_lam.len() {
                    if after_lam[j] == b'_' && after_lam[j + 1] == b'_' {
                        split = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(idx) = split {
                    (&after_lam[..idx], Some(&after_lam[idx + 2..]))
                } else {
                    (b"", None)
                }
            } else if let Some(after_sep) = rest.strip_prefix(b"__") {
                (b"", Some(after_sep))
            } else {
                (b"", None)
            };

        let Some(name_bytes) = name_part else {
            // Legacy bare `__baml_fn_<id>` symbol without readable suffix.
            push_bytes(out, pos, s);
            return;
        };

        // Convert `__` separators to `::` while preserving single `_` inside identifiers.
        let mut k = 0usize;
        while k < name_bytes.len() {
            if k + 1 < name_bytes.len() && name_bytes[k] == b'_' && name_bytes[k + 1] == b'_' {
                push_bytes(out, pos, b"::");
                k += 2;
            } else {
                push_bytes(out, pos, &[name_bytes[k]]);
                k += 1;
            }
        }

        if rest.starts_with(b"_lam_") && !kind_tag.is_empty() {
            push_bytes(out, pos, b"#lambda_");
            push_bytes(out, pos, kind_tag);
        } else if !kind_tag.is_empty() {
            push_bytes(out, pos, kind_tag);
        }
    }

    /// Writes a human-readable diagnostic hint based on signal, `fault_addr`,
    /// `sp`, and optional faulting instruction word into `buf` (zero allocation).
    pub(super) fn push_crash_hint(
        buf: &mut [u8],
        pos: &mut usize,
        sig: libc::c_int,
        fault_addr: usize,
        sp: usize,
        aarch64_trap_insn: Option<u32>,
    ) {
        if sig == libc::SIGILL || sig == libc::SIGTRAP {
            if let Some(insn) = aarch64_trap_insn {
                // Cranelift's AArch64 backend emits `udf #0xc11f` (`0x0000_c11f`)
                // for all IR traps (`TermUnreachable`, missing terminator, unanchored
                // GC call, etc.), recording the specific trap code in out-of-band metadata.
                if insn == 0x0000_c11f {
                    push_bytes(
                        buf,
                        pos,
                        b"  hint: Cranelift trap (udf #0xc11f -- BAML MIR Terminator::Unreachable or compiled invariant trap)\n",
                    );
                    return;
                }
                // Generic AArch64 `udf #imm16` (`[31:16] == 0`) or `brk #imm16` (`0xd420_0000`).
                if (insn & 0xffff_0000) == 0 || (insn & 0xffe0_001f) == 0xd420_0000 {
                    push_bytes(
                        buf,
                        pos,
                        b"  hint: AArch64 trap instruction (udf/brk -- compiled invariant or breakpoint trap)\n",
                    );
                    return;
                }
            }
            push_bytes(
                buf,
                pos,
                b"  hint: SIGILL/SIGTRAP often indicates a Cranelift trap (e.g. TermUnreachable) or invalid instruction\n",
            );
            return;
        }

        if sig == libc::SIGFPE {
            push_bytes(
                buf,
                pos,
                b"  hint: arithmetic trap (integer divide/remainder by zero or INT64_MIN / -1 overflow)\n",
            );
            return;
        }

        if fault_addr == 0 {
            push_bytes(buf, pos, b"  hint: null pointer dereference\n");
            return;
        }

        if fault_addr < 0x1000 {
            push_bytes(
                buf,
                pos,
                b"  hint: near-null pointer dereference (offset +0x",
            );
            push_hex_compact(buf, pos, fault_addr);
            push_bytes(
                buf,
                pos,
                b" from null -- likely uninitialized/null object header or slot read)\n",
            );
            return;
        }

        if sp != 0 && fault_addr.abs_diff(sp) < 0x10000 {
            push_bytes(
                buf,
                pos,
                b"  hint: fault_addr is within 64 KiB of sp -- likely fiber/thread stack overflow (guard page hit)\n",
            );
            return;
        }

        // Detect little-endian printable ASCII bytes (e.g. inline `SmallString` payload
        // mistakenly dereferenced as a heap object pointer, like `0x0000006f6f462e73` = `"s.Foo"`).
        let raw_bytes = (fault_addr as u64).to_le_bytes();
        let mut len = raw_bytes.len();
        while len > 0 && raw_bytes[len - 1] == 0 {
            len -= 1;
        }
        if len >= 3 && raw_bytes[..len].iter().all(|&b| (0x20..=0x7e).contains(&b)) {
            push_bytes(buf, pos, b"  hint: fault_addr bytes decode as ASCII \"");
            push_bytes(buf, pos, &raw_bytes[..len]);
            push_bytes(
                buf,
                pos,
                b"\" -- likely inline SmallString / value-tag confusion (payload dereferenced as heap pointer)\n",
            );
        }
    }

    #[derive(Clone, Copy, Default)]
    struct CrashRegs {
        pc: usize,
        #[allow(dead_code)]
        lr: usize,
        fp: usize,
        sp: usize,
        has_regs: bool,
    }

    #[allow(unused_variables)]
    unsafe fn extract_regs(ucontext: *mut c_void) -> CrashRegs {
        if ucontext.is_null() {
            return CrashRegs::default();
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
            if uc.uc_mcontext.is_null() {
                return CrashRegs::default();
            }
            let ss = unsafe { &(*uc.uc_mcontext).__ss };
            #[allow(clippy::cast_possible_truncation)]
            CrashRegs {
                pc: ss.__pc as usize,
                lr: ss.__lr as usize,
                fp: ss.__fp as usize,
                sp: ss.__sp as usize,
                has_regs: true,
            }
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
            if uc.uc_mcontext.is_null() {
                return CrashRegs::default();
            }
            let ss = unsafe { &(*uc.uc_mcontext).__ss };
            #[allow(clippy::cast_possible_truncation)]
            CrashRegs {
                pc: ss.__rip as usize,
                lr: 0,
                fp: ss.__rbp as usize,
                sp: ss.__rsp as usize,
                has_regs: true,
            }
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
            let mc = &uc.uc_mcontext;
            #[allow(clippy::cast_possible_truncation)]
            CrashRegs {
                pc: mc.pc as usize,
                lr: mc.regs[30] as usize,
                fp: mc.regs[29] as usize,
                sp: mc.sp as usize,
                has_regs: true,
            }
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            any(target_env = "gnu", target_env = "musl")
        ))]
        {
            let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
            let gregs = &uc.uc_mcontext.gregs;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            CrashRegs {
                pc: gregs[libc::REG_RIP as usize] as usize,
                lr: 0,
                fp: gregs[libc::REG_RBP as usize] as usize,
                sp: gregs[libc::REG_RSP as usize] as usize,
                has_regs: true,
            }
        }
        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(
                target_os = "linux",
                target_arch = "x86_64",
                any(target_env = "gnu", target_env = "musl")
            ),
        )))]
        {
            CrashRegs::default()
        }
    }

    pub(super) fn format_frame_line(
        line: &mut [u8],
        frame_idx: usize,
        pc: usize,
        resolved: Option<(&[u8], usize)>,
    ) -> usize {
        let mut pos = 0usize;
        push_bytes(line, &mut pos, b"  #");
        push_u64_dec(line, &mut pos, frame_idx as u64);
        if frame_idx < 10 {
            push_bytes(line, &mut pos, b"  0x");
        } else {
            push_bytes(line, &mut pos, b" 0x");
        }
        push_hex(line, &mut pos, pc);
        if let Some((name_bytes, offset)) = resolved {
            let mut suffix = [0u8; 24];
            let mut suffix_len = 0usize;
            push_bytes(&mut suffix, &mut suffix_len, b" + 0x");
            push_hex_compact(&mut suffix, &mut suffix_len, offset);

            // Reserve space for ` + 0x<offset>` and the terminating `\n` so
            // arbitrarily long function names truncate cleanly instead of
            // dropping the offset or merging the next frame onto this line.
            if pos + 2 + suffix_len < line.len() {
                push_bytes(line, &mut pos, b"  ");
                let max_name = line.len().saturating_sub(pos + suffix_len + 1);
                let mut name_len = name_bytes.len().min(max_name);
                // Avoid splitting a multi-byte UTF-8 code point.
                while name_len > 0
                    && name_len < name_bytes.len()
                    && (name_bytes[name_len] & 0xC0) == 0x80
                {
                    name_len -= 1;
                }
                push_bytes(line, &mut pos, &name_bytes[..name_len]);
                push_bytes(line, &mut pos, &suffix[..suffix_len]);
            }
        }
        if pos < line.len() {
            line[pos] = b'\n';
            pos += 1;
        } else if !line.is_empty() {
            line[line.len() - 1] = b'\n';
            pos = line.len();
        }
        pos
    }

    unsafe fn write_frame_line(frame_idx: usize, pc: usize) {
        // Strictly async-signal-safe: zero `dladdr` / dynamic-loader calls and zero
        // heap allocations. Resolves compiled BAML frames via the lock-free static
        // `.rodata` symbol table registered at startup; non-BAML runtime frames
        // print their raw PC for offline symbolication (`addr2line`/`atos`).
        let mut line = [0u8; 320];
        let pos = format_frame_line(
            &mut line,
            frame_idx,
            pc,
            bex2_abi::lookup_compiled_fn_symbol(pc),
        );
        unsafe {
            let _ = libc::write(2, line.as_ptr().cast(), pos);
        }
    }

    /// Arms a deliverable 2-second `SIGALRM` watchdog (`SIG_DFL` + unblocked on the
    /// crash owner thread) so a full blocking stderr pipe can never stall process
    /// termination indefinitely. Returns `true` only if `SIGALRM` was successfully
    /// reset, unblocked, and armed.
    unsafe fn arm_crash_watchdog() -> bool {
        let mut set: libc::sigset_t = unsafe { mem::zeroed() };
        if unsafe { libc::sigemptyset(&raw mut set) } != 0
            || unsafe { libc::sigaddset(&raw mut set, libc::SIGALRM) } != 0
        {
            return false;
        }
        if unsafe { libc::signal(libc::SIGALRM, libc::SIG_DFL) } == libc::SIG_ERR {
            return false;
        }
        if unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const set, ptr::null_mut()) } != 0
        {
            return false;
        }
        unsafe {
            let _ = libc::alarm(2);
        }
        true
    }

    unsafe extern "C" fn handle_crash_signal(
        sig: libc::c_int,
        info: *mut libc::siginfo_t,
        ucontext: *mut c_void,
    ) {
        let me = current_thread_token();
        match CRASH_OWNER_THREAD.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                CRASH_OWNER_SIG.store(sig, Ordering::Relaxed);
            }
            Err(owner) if owner == me => {
                // Recursive fault on the crashing thread itself: bail out immediately,
                // preserving the original fatal signal identity if already recorded.
                let orig_sig = CRASH_OWNER_SIG.load(Ordering::Relaxed);
                let exit_sig = if orig_sig > 0 { orig_sig } else { sig };
                unsafe { libc::_exit(128 + exit_sig) };
            }
            Err(_) => {
                // Another thread is already writing the crash report and will call `_exit`.
                // Park briefly so we don't interleave stderr or kill the process mid-backtrace.
                loop {
                    unsafe { libc::pause() };
                }
            }
        }

        // Arm a deliverable 2-second `SIGALRM` watchdog BEFORE the very first
        // stderr write so a full blocking stderr pipe can never stall process
        // termination. If watchdog setup fails, exit immediately rather than
        // risking an unbounded block.
        if !unsafe { arm_crash_watchdog() } {
            unsafe { libc::_exit(128 + sig) };
        }

        let fault_addr = unsafe { siginfo_fault_addr(info) };
        let code = unsafe { siginfo_code(info) };
        let regs = unsafe { extract_regs(ucontext) };

        #[cfg(target_arch = "aarch64")]
        let trap_insn = if (sig == libc::SIGILL || sig == libc::SIGTRAP)
            && regs.pc >= 0x10000
            && regs.pc.trailing_zeros() >= 2
        {
            Some(unsafe { *(regs.pc as *const u32) })
        } else {
            None
        };
        #[cfg(not(target_arch = "aarch64"))]
        let trap_insn: Option<u32> = None;

        // 1. Flush header + registers + diagnostic hint FIRST so raw crash details
        //    always reach stderr even if subsequent symbolication/unwinding faults.
        let mut buf = [0u8; 512];
        let mut pos = 0usize;

        push_bytes(&mut buf, &mut pos, b"baml fatal signal ");
        #[allow(clippy::cast_sign_loss)]
        push_u64_dec(&mut buf, &mut pos, sig.max(0) as u64);
        push_bytes(&mut buf, &mut pos, b" (");
        push_bytes(&mut buf, &mut pos, signal_name(sig));
        if let Some(code_name) = si_code_name(sig, code) {
            push_bytes(&mut buf, &mut pos, b" / ");
            push_bytes(&mut buf, &mut pos, code_name);
        }
        push_bytes(&mut buf, &mut pos, b") fault_addr=0x");
        push_hex(&mut buf, &mut pos, fault_addr);

        if regs.has_regs {
            #[cfg(target_arch = "aarch64")]
            {
                push_bytes(&mut buf, &mut pos, b"\n  pc=0x");
                push_hex(&mut buf, &mut pos, regs.pc);
                push_bytes(&mut buf, &mut pos, b" lr=0x");
                push_hex(&mut buf, &mut pos, regs.lr);
                push_bytes(&mut buf, &mut pos, b" fp=0x");
                push_hex(&mut buf, &mut pos, regs.fp);
                push_bytes(&mut buf, &mut pos, b" sp=0x");
                push_hex(&mut buf, &mut pos, regs.sp);
            }
            #[cfg(target_arch = "x86_64")]
            {
                push_bytes(&mut buf, &mut pos, b"\n  rip=0x");
                push_hex(&mut buf, &mut pos, regs.pc);
                push_bytes(&mut buf, &mut pos, b" rsp=0x");
                push_hex(&mut buf, &mut pos, regs.sp);
                push_bytes(&mut buf, &mut pos, b" rbp=0x");
                push_hex(&mut buf, &mut pos, regs.fp);
            }
        }
        push_bytes(&mut buf, &mut pos, b"\n");
        push_crash_hint(&mut buf, &mut pos, sig, fault_addr, regs.sp, trap_insn);

        unsafe {
            let _ = libc::write(2, buf.as_ptr().cast(), pos);
        }

        // 2. Flush the backtrace header and faulting frame `#0` BEFORE touching
        //    `fp` (so a bad frame record can never discard `#0`), then walk caller
        //    frames purely in memory before symbolicating `#1..`.
        if regs.has_regs && regs.pc != 0 {
            let hdr = b"stack backtrace:\n";
            unsafe {
                let _ = libc::write(2, hdr.as_ptr().cast(), hdr.len());
                write_frame_line(0, regs.pc);
            }

            let mut caller_pcs = [0usize; MAX_BACKTRACE_FRAMES - 1];
            let mut caller_count = 0usize;

            let word = mem::size_of::<usize>();
            let mut fp = regs.fp;
            let fp_in_stack_bounds = |cand: usize| -> bool {
                regs.sp >= 0x10000
                    && cand >= regs.sp
                    && cand - regs.sp <= MAX_FRAME_STEP
                    && (cand & (word - 1)) == 0
            };

            // On aarch64, a leaf function may crash before saving `lr` into the
            // frame record. Include `lr` as frame #1 if it differs from the first
            // saved return address on the frame chain.
            #[cfg(target_arch = "aarch64")]
            if regs.lr != 0 && regs.lr != regs.pc && caller_count < caller_pcs.len() {
                let first_saved_lr = if fp_in_stack_bounds(fp) {
                    unsafe { *((fp + word) as *const usize) }
                } else {
                    0
                };
                if first_saved_lr != regs.lr {
                    caller_pcs[caller_count] = regs.lr;
                    caller_count += 1;
                }
            }

            while caller_count < caller_pcs.len() && fp_in_stack_bounds(fp) {
                let next_fp = unsafe { *(fp as *const usize) };
                let ret_pc = unsafe { *((fp + word) as *const usize) };
                if ret_pc == 0 {
                    break;
                }
                // `ret_pc` points to the instruction after the call; look up `ret_pc - 1`
                // so tail/noreturn calls at the end of a function stay inside the caller.
                caller_pcs[caller_count] = ret_pc.saturating_sub(1);
                caller_count += 1;
                if next_fp == 0 || next_fp <= fp || next_fp.saturating_sub(fp) > MAX_FRAME_STEP {
                    break;
                }
                fp = next_fp;
            }

            for (idx, &pc) in caller_pcs[..caller_count].iter().enumerate() {
                unsafe { write_frame_line(idx + 1, pc) };
            }
        }

        unsafe {
            libc::_exit(128 + sig);
        }
    }

    /// Cached `dladdr` + BAML demangler used by `bex2_abi::OSWorker::build_error_context`
    /// to populate live `baml.errors.StackTrace` frames on exceptions & panics.
    fn resolve_pc_cached(pc: usize) -> Option<String> {
        static CACHE: OnceLock<RwLock<HashMap<usize, Option<String>>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
        if let Ok(guard) = cache.read()
            && let Some(hit) = guard.get(&pc)
        {
            return hit.clone();
        }

        let lookup_pc = pc.saturating_sub(1);
        let mut info: libc::Dl_info = unsafe { mem::zeroed() };
        let resolved = if unsafe { libc::dladdr(lookup_pc as *const c_void, &raw mut info) } != 0
            && !info.dli_sname.is_null()
        {
            let sym_bytes = unsafe { CStr::from_ptr(info.dli_sname) }.to_bytes();
            let mut buf = [0u8; 256];
            let mut pos = 0usize;
            demangle_baml_symbol_into(sym_bytes, &mut buf, &mut pos);
            let sym_addr = info.dli_saddr as usize;
            if lookup_pc >= sym_addr {
                push_bytes(&mut buf, &mut pos, b" + 0x");
                push_hex_compact(&mut buf, &mut pos, lookup_pc - sym_addr);
            }
            Some(String::from_utf8_lossy(&buf[..pos]).into_owned())
        } else {
            None
        };

        if let Ok(mut guard) = cache.write() {
            if guard.len() > 8192 {
                guard.clear();
            }
            guard.insert(pc, resolved.clone());
        }
        resolved
    }

    /// Registers the cached `dladdr` fallback symbol resolver for
    /// `baml.errors.StackTrace` without overriding a host-provided resolver or
    /// altering any OS signal dispositions (safe for embeddable `run_packed_cli`).
    pub(super) fn register_symbol_resolver_once() {
        static REGISTERED: Once = Once::new();
        REGISTERED.call_once(|| {
            bex2_abi::register_default_symbol_resolver(resolve_pc_cached);
        });
    }

    /// Installs BAML's fatal signal handlers and alt-stack (invoked only from
    /// the standalone `baml_rt_main` process entrypoint and unit tests).
    pub(super) fn install_signal_handlers_once() {
        static INSTALLED: Once = Once::new();
        register_symbol_resolver_once();
        INSTALLED.call_once(|| unsafe {
            let alt = libc::stack_t {
                ss_sp: (&raw mut ALT_STACK_MEM.0).cast(),
                ss_size: ALT_STACK_SIZE,
                ss_flags: 0,
            };
            let _ = libc::sigaltstack(&raw const alt, ptr::null_mut());
            let mut act: libc::sigaction = mem::zeroed();
            act.sa_sigaction = handle_crash_signal as *const () as usize;
            // Keep handler installed across threads (with `SA_NODEFER` so a recursive
            // fault on the *same* thread immediately re-enters our recursion guard and
            // exits cleanly rather than deadlocking on a masked signal).
            act.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_NODEFER;
            for sig in [
                libc::SIGSEGV,
                libc::SIGBUS,
                libc::SIGILL,
                libc::SIGFPE,
                libc::SIGTRAP,
            ] {
                let _ = libc::sigaction(sig, &raw const act, ptr::null_mut());
            }
        });
    }
}

#[cfg(all(test, unix))]
mod crash_handler_tests {
    use super::crash_signal_handler::{demangle_baml_symbol_into, push_crash_hint};

    fn demangle(raw: &str) -> String {
        let mut buf = [0u8; 256];
        let mut pos = 0usize;
        demangle_baml_symbol_into(raw.as_bytes(), &mut buf, &mut pos);
        String::from_utf8_lossy(&buf[..pos]).into_owned()
    }

    fn hint(sig: libc::c_int, fault_addr: usize, sp: usize, insn: Option<u32>) -> String {
        let mut buf = [0u8; 256];
        let mut pos = 0usize;
        push_crash_hint(&mut buf, &mut pos, sig, fault_addr, sp, insn);
        String::from_utf8_lossy(&buf[..pos]).into_owned()
    }

    #[test]
    fn demangles_readable_baml_symbols() {
        assert_eq!(
            demangle("___baml_fn_421__baml_mir_linker__MirLinker__link"),
            "baml_mir_linker::MirLinker::link"
        );
        assert_eq!(
            demangle("__baml_fn_99_value__baml_db__load_file"),
            "baml_db::load_file (value)"
        );
        assert_eq!(
            demangle("___baml_fn_17_lam_0_1__bamlc__run_tests"),
            "bamlc::run_tests#lambda_0_1"
        );
        assert_eq!(demangle("___baml_fn_421"), "__baml_fn_421");
    }

    #[test]
    fn formats_diagnostic_crash_hints() {
        assert!(hint(libc::SIGSEGV, 0, 0x7fff_0000, None).contains("null pointer"));
        assert!(hint(libc::SIGSEGV, 0x20, 0x7fff_0000, None).contains("+0x20"));
        let ascii = hint(libc::SIGBUS, 0x0000_006f_6f46_2e73, 0x7fff_0000, None);
        assert!(ascii.contains("\"s.Foo\""), "got: {ascii}");
        let guard = hint(libc::SIGSEGV, 0x1000_2000, 0x1000_4000, None);
        assert!(guard.contains("stack overflow"), "got: {guard}");
        let trap = hint(libc::SIGILL, 0, 0x7fff_0000, Some(0x0000_c11f));
        assert!(trap.contains("udf #0xc11f"), "got: {trap}");
        assert!(trap.contains("Terminator::Unreachable"), "got: {trap}");
    }

    #[inline(never)]
    fn trigger_near_null_segv() -> ! {
        unsafe {
            let p = 0x20usize as *const usize;
            let _ = std::ptr::read_volatile(p);
            std::hint::unreachable_unchecked()
        }
    }

    #[inline(never)]
    fn trigger_unreachable_sigill() -> ! {
        #[cfg(target_arch = "aarch64")]
        unsafe {
            // Exact opcode emitted by Cranelift's AArch64 backend for IR traps.
            std::arch::asm!("udf #0xc11f", options(noreturn));
        }
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::asm!("ud2", options(noreturn));
        }
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        unsafe {
            libc::raise(libc::SIGILL);
            libc::_exit(128 + libc::SIGILL);
        }
    }

    fn run_forked_crash(crash_fn: fn() -> !) -> (i32, String) {
        use std::{io::Read, os::fd::FromRawFd};

        super::crash_signal_handler::install_signal_handlers_once();
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            unsafe {
                libc::close(fds[0]);
                libc::dup2(fds[1], 2);
                libc::close(fds[1]);
            }
            crash_fn();
        }
        unsafe { libc::close(fds[1]) };
        let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        let mut stderr = String::new();
        let _ = reader.read_to_string(&mut stderr);
        let mut status = 0i32;
        unsafe { libc::waitpid(pid, &raw mut status, 0) };
        let exit_code = if libc::WIFEXITED(status) {
            libc::WEXITSTATUS(status)
        } else {
            -1
        };
        (exit_code, stderr)
    }

    #[test]
    fn live_signal_handler_prints_registers_hint_and_backtrace_on_segv_and_sigill() {
        static TEST_FN_NAME: &[u8] = b"test_pkg::trigger_near_null_segv";
        let fn_addr = trigger_near_null_segv as *const () as usize;
        // SAFETY: `TEST_FN_NAME` is `'static` UTF-8 bytes.
        unsafe {
            bex2_abi::register_compiled_fn_symbols(&[bex2_abi::CompiledFnSymbol {
                start_pc: bex2_heap_types::AbiUsize::new(fn_addr),
                code_size: 256,
                #[allow(clippy::cast_possible_truncation)]
                name_len: TEST_FN_NAME.len() as u32,
                name_ptr: bex2_heap_types::AbiPtr::new(TEST_FN_NAME.as_ptr()),
            }]);
        }

        let (code_segv, out_segv) = run_forked_crash(trigger_near_null_segv);
        assert_eq!(code_segv, 128 + libc::SIGSEGV, "stderr:\n{out_segv}");
        assert!(out_segv.contains("SIGSEGV"), "stderr:\n{out_segv}");
        assert!(
            out_segv.contains("fault_addr=0x0000000000000020"),
            "stderr:\n{out_segv}"
        );
        assert!(out_segv.contains("+0x20"), "stderr:\n{out_segv}");
        assert!(out_segv.contains("stack backtrace:"), "stderr:\n{out_segv}");
        assert!(out_segv.contains("#0  0x"), "stderr:\n{out_segv}");
        assert!(
            out_segv.contains("test_pkg::trigger_near_null_segv + 0x"),
            "expected lock-free symtab resolution without dladdr, stderr:\n{out_segv}"
        );

        let (code_ill, out_ill) = run_forked_crash(trigger_unreachable_sigill);
        assert_eq!(code_ill, 128 + libc::SIGILL, "stderr:\n{out_ill}");
        assert!(out_ill.contains("SIGILL"), "stderr:\n{out_ill}");
        #[cfg(target_arch = "aarch64")]
        assert!(
            out_ill.contains("Terminator::Unreachable"),
            "stderr:\n{out_ill}"
        );
        assert!(out_ill.contains("stack backtrace:"), "stderr:\n{out_ill}");
        assert!(out_ill.contains("#0  0x"), "stderr:\n{out_ill}");
    }

    #[test]
    fn format_frame_line_preserves_offset_and_newline_for_long_names() {
        let long_name = "pkg::".to_string() + &"a".repeat(400);
        let mut buf = [0u8; 320];
        let len = super::crash_signal_handler::format_frame_line(
            &mut buf,
            0,
            0x1234_5678,
            Some((long_name.as_bytes(), 0x4c)),
        );
        let rendered = std::str::from_utf8(&buf[..len]).expect("valid UTF-8");
        assert!(rendered.ends_with(" + 0x4c\n"), "rendered: {rendered:?}");
        assert!(rendered.starts_with("  #0  0x"), "rendered: {rendered:?}");
    }
}

struct MainCliPayload {
    export_table: *const ExportTable,
    pack_dispatch: *const PackDispatch,
    stack_maps: *const usize,
    unwind_table: *const UnwindTable,
    init_fn: Option<ProgramInitFn>,
    global_count: usize,
}
// SAFETY: Program metadata tables emitted by Cranelift are immutable `'static` globals.
unsafe impl Send for MainCliPayload {}

/// C ABI entrypoint for one exported function in a shared library.
/// Uses the calling thread and leaves the host's signal handlers in place.
/// Generated code registers process-lifetime symbol metadata. The host must
/// keep the library loaded until process exit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_run_library(
    argc: c_int,
    argv: *const *const c_char,
    export_table: *const ExportTable,
    pack_dispatch: *const PackDispatch,
    stack_maps: *const usize,
    unwind_table: *const UnwindTable,
    init_fn: Option<ProgramInitFn>,
    global_count: usize,
) -> c_int {
    std::panic::catch_unwind(|| unsafe {
        run_packed_cli(
            &read_c_args(argc, argv),
            export_table,
            pack_dispatch,
            stack_maps,
            unwind_table,
            init_fn,
            global_count,
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        )
    })
    .unwrap_or(1)
}

unsafe fn read_c_args(argc: c_int, argv: *const *const c_char) -> Vec<String> {
    let mut args = Vec::new();
    if let Ok(count) = usize::try_from(argc)
        && !argv.is_null()
    {
        for i in 0..count {
            let ptr = unsafe { *argv.add(i) };
            let value = if ptr.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            args.push(value);
        }
    }
    args
}

/// C-ABI entrypoint invoked by linked packed executables (`main` -> `baml_rt_main`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_main(
    argc: c_int,
    argv: *const *const c_char,
    export_table: *const ExportTable,
    pack_dispatch: *const PackDispatch,
    stack_maps: *const usize,
    unwind_table: *const UnwindTable,
    init_fn: Option<ProgramInitFn>,
    global_count: usize,
) -> c_int {
    #[cfg(target_arch = "x86_64")]
    assert!(
        std::arch::is_x86_feature_detected!("cmpxchg16b"),
        "bex2 requires x86-64 CMPXCHG16B (CX16) support for lock-free 128-bit GC slots"
    );

    #[cfg(unix)]
    crash_signal_handler::install_signal_handlers_once();
    let args = unsafe { read_c_args(argc, argv) };

    // Invert OS Thread 0: reserve Thread 0 for `OsThread::main()`'s mailbox
    // (0% idle CPU, zero macOS WindowServer/AppKit touch until user code asks for it)
    // and run `run_packed_cli` + `BexScheduler` Worker 0 on a background OS thread
    // so all `N` CPU cores remain available to BAML tasks.
    let main_thread = bex2_scheduler::os_thread::init_main_thread();

    let payload = MainCliPayload {
        export_table,
        pack_dispatch,
        stack_maps,
        unwind_table,
        init_fn,
        global_count,
    };

    let exit_code = Arc::new(std::sync::atomic::AtomicI32::new(1));
    let exit_code_bg = Arc::clone(&exit_code);
    let main_thread_bg = Arc::clone(&main_thread);

    let worker0_handle = std::thread::Builder::new()
        .name("bex2-os-worker-0".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            struct ShutdownOnExit {
                main_thread: Arc<bex2_scheduler::os_thread::OsThreadHandle>,
                exit_code: Arc<std::sync::atomic::AtomicI32>,
            }
            impl Drop for ShutdownOnExit {
                fn drop(&mut self) {
                    let code = self.exit_code.load(std::sync::atomic::Ordering::Acquire);
                    // Atomically set `shutdown_requested` and inspect `in_loop` under
                    // the mailbox lock so a concurrent `enter_loop_async` cannot slip in.
                    if self.main_thread.request_shutdown() {
                        std::process::exit(code);
                    }
                }
            }

            #[cfg(unix)]
            let _alt_stack = bex2_scheduler::os_thread::install_thread_alt_stack();
            let payload = payload;
            let _shutdown_guard = ShutdownOnExit {
                main_thread: main_thread_bg,
                exit_code: Arc::clone(&exit_code_bg),
            };
            // Pass unlocked `Stdout`/`Stderr` handles (each write locks briefly and
            // releases) rather than holding `StdoutLock`/`StderrLock` across
            // `Scheduler::run_root_task`, which would deadlock any worker thread
            // writing to stdout/stderr.
            let mut stdout = std::io::stdout();
            let mut stderr = std::io::stderr();
            let code = unsafe {
                run_packed_cli(
                    &args,
                    payload.export_table,
                    payload.pack_dispatch,
                    payload.stack_maps,
                    payload.unwind_table,
                    payload.init_fn,
                    payload.global_count,
                    &mut stdout,
                    &mut stderr,
                )
            };
            let _ = stdout.flush();
            let _ = stderr.flush();
            exit_code_bg.store(code, std::sync::atomic::Ordering::Release);
        })
        .expect("spawn bex2-os-worker-0 thread");

    main_thread.pump_until_shutdown();
    let _ = worker0_handle.join();
    exit_code.load(std::sync::atomic::Ordering::Acquire)
}

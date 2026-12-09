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
    sync::{Arc, Mutex},
};

use baml_type::{Literal, RealizedTy};
use bex2_abi::{
    EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, HOOK_STEP_DONE,
    HOOK_STEP_TAIL_CALL, HookStepOut, OSWorker, PACK_MODE_LIBRARY, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget, ProgramInitFn, TrampolineFn, UnwindTable,
    WellKnownClass, array_storage_data_ptr, instance_slots_ptr, value_as_raw_ptr, value_layout,
    value_to_parts,
};
use bex2_heap::StackMaps;
use bex2_heap_types::{
    ArrayObject, EnumObject, InstanceObject, ObjectLayout, TypeHead, TypeObject, Value,
};
use bex2_scheduler::Scheduler;

use crate::{
    json::{JsonReadOpts, parse_enum_variant_str},
    ops::{format_value_to_string, raw_str, read_str, snapshot_array_len_and_storage},
    resumable::{
        baml_rt_driver_resume, baml_rt_json_stringify_start, baml_rt_value_to_string_start,
        start_json_parse_from_node, start_json_parse_from_str,
    },
};

static ARGV_OVERRIDE: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Returns the configured CLI `argv` override, falling back to `std::env::args()`.
pub fn argv_snapshot() -> Vec<String> {
    if let Some(args) = ARGV_OVERRIDE.lock().unwrap().as_ref() {
        args.clone()
    } else {
        std::env::args().collect()
    }
}

struct ArgvOverrideGuard(Option<Vec<String>>);

impl ArgvOverrideGuard {
    fn install(argv: Vec<String>) -> Self {
        let prev = ARGV_OVERRIDE.lock().unwrap().replace(argv);
        Self(prev)
    }
}

impl Drop for ArgvOverrideGuard {
    fn drop(&mut self) {
        *ARGV_OVERRIDE.lock().unwrap() = self.0.take();
    }
}

struct SchedulerDetachGuard(Arc<Scheduler>);

impl Drop for SchedulerDetachGuard {
    fn drop(&mut self) {
        self.0.detach();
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

    let maps = unsafe { StackMaps::decode(stack_maps) };
    let mut worker = OSWorker::new_standalone(global_count, maps, unwind_table);
    let _argv_guard = ArgvOverrideGuard::install(args.to_vec());
    let scheduler = SchedulerDetachGuard(Scheduler::new(Arc::clone(worker.runtime())));

    // 1. Run global package `$init` routine inside a real `BexTask` through the
    // per-`Runtime` once-guard (so `$init` can freely `spawn`, `await`, `sleep`,
    // suspend on async I/O, and migrate across `OSWorker`s, and initialized globals
    // are ready for any custom `FromJson` hooks invoked during CLI argument parsing).
    if let Some(init) = init_fn {
        unsafe { scheduler.0.run_program_init_once(&mut worker, init) };
        if let Some((exc, ctx)) = worker.take_exception() {
            if let Some(code) = extract_exit_code(&worker, exc) {
                return code;
            }
            unsafe {
                report_exception(
                    &scheduler.0,
                    &mut worker,
                    "initialization failed",
                    exc,
                    ctx,
                    stderr,
                );
            }
            if worker.heap().has_cleanup_activity() {
                scheduler.0.drain_all_finalizers_for_exit(&mut worker);
            }
            return 1;
        }
    }

    let dispatch = unsafe { &*pack_dispatch };
    let prog_name = unsafe {
        let n = raw_str(dispatch.program_name_ptr, dispatch.program_name_len);
        if n.is_empty() {
            args.first().map_or("baml-app", String::as_str)
        } else {
            n
        }
    };

    let targets = if dispatch.target_count == 0 || dispatch.targets_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(dispatch.targets_ptr, dispatch.target_count) }
    };
    let funcs = if table.func_count == 0 || table.funcs_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(table.funcs_ptr, table.func_count) }
    };

    // 2. Resolve dispatch mode -> selected ExportedFunc, optional subcommand name, and remaining argv.
    let (func, subcmd_label, func_args): (&ExportedFunc, Option<&str>, &[String]) =
        match dispatch.mode {
            PACK_MODE_LIBRARY => {
                let _ = writeln!(
                    stderr,
                    "error: `{prog_name}` was built as a library (no CLI entrypoint)"
                );
                return 2;
            }
            PACK_MODE_SINGLE => {
                let Some(target) = targets.first() else {
                    let _ = writeln!(
                        stderr,
                        "error: `{prog_name}` has no configured entry target"
                    );
                    return 2;
                };
                let Some(func) = funcs.get(target.func_index) else {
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
                    let name = unsafe { raw_str(t.subcommand_ptr, t.subcommand_len) };
                    name == sub
                });
                let Some(target) = matched else {
                    let _ = writeln!(stderr, "error: unknown subcommand `{sub}`");
                    unsafe { print_program_usage(prog_name, targets, funcs, stderr) };
                    return 2;
                };
                let Some(func) = funcs.get(target.func_index) else {
                    let _ = writeln!(
                        stderr,
                        "error: invalid function index {}",
                        target.func_index
                    );
                    return 2;
                };
                let sub_name = unsafe { raw_str(target.subcommand_ptr, target.subcommand_len) };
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
        unsafe { std::slice::from_raw_parts(func.params_ptr, func.param_count) }
    };

    let mark = worker.root_mark();
    let parsed_indices =
        match unsafe { parse_cli_arguments(&scheduler.0, &mut worker, params, func_args) } {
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
        scheduler.0.run_root_task_with_init(
            &mut worker,
            init_fn,
            func.trampoline,
            args_ptr,
            args_len,
        )
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let out = {
        let mut out_val = Value::NULL;
        let w_ptr = ptr::from_mut(worker.as_mut()).cast::<c_void>();
        unsafe { (func.trampoline)(w_ptr, args_ptr, args_len, &raw mut out_val, ptr::null(), 0) };
        out_val
    };
    worker.pop_external_roots_to(ext_mark);
    drop(call_args);

    // 4. Check for uncaught exceptions or format and write return value to stdout.
    let exit_code = if let Some((exc, ctx)) = worker.take_exception() {
        if let Some(code) = extract_exit_code(&worker, exc) {
            code
        } else {
            unsafe {
                report_exception(
                    &scheduler.0,
                    &mut worker,
                    "uncaught exception",
                    exc,
                    ctx,
                    stderr,
                );
            }
            let _ = stderr.flush();
            1
        }
    } else if let Err(err) =
        unsafe { write_return_value(&scheduler.0, &mut worker, out, func.return_ty, stdout) }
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
        scheduler.0.drain_all_finalizers_for_exit(&mut worker);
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
    let mut name_to_idx: HashMap<&str, usize> = HashMap::with_capacity(params.len());
    for (i, p) in params.iter().enumerate() {
        let name = unsafe { raw_str(p.name_ptr, p.name_len) };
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
            let is_bool = unsafe { is_bool_or_optional_bool(params[p_idx].ty) };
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
        let name = unsafe { raw_str(param.name_ptr, param.name_len) };
        let val = if let Some(raw_val) = flag_values.get(&idx) {
            Some(
                unsafe { parse_cli_scalar_or_json(scheduler, worker, raw_val, param.ty) }
                    .map_err(|e| format!("invalid value for `--{name}`: {e}"))?,
            )
        } else if let Some(node) = json_obj.as_ref().and_then(|m| m.get(name)) {
            Some(
                unsafe { cli_parse_json_node(scheduler, worker, node, param.ty) }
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
                let member_obj = TypeObject::new(None, member.clone());
                if let Ok(v) = unsafe {
                    parse_cli_scalar_or_json_ty(
                        scheduler,
                        worker,
                        raw,
                        member,
                        &raw const member_obj,
                    )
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
        if let Some(ctx_str) = unsafe { cli_format_value(scheduler, worker, cur_ctx) } {
            if !ctx_str.is_empty() {
                let _ = writeln!(stderr, "  {ctx_str}");
            }
        } else {
            let _ = worker.take_exception();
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
        let sub = unsafe { raw_str(t.subcommand_ptr, t.subcommand_len) };
        let doc = funcs
            .get(t.func_index)
            .map_or("", |f| unsafe { raw_str(f.doc_ptr, f.doc_len) });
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
    let fname = unsafe { raw_str(func.name_ptr, func.name_len) };
    let doc = unsafe { raw_str(func.doc_ptr, func.doc_len) };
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
        unsafe { std::slice::from_raw_parts(func.params_ptr, func.param_count) }
    };
    if !params.is_empty() {
        let _ = writeln!(out, "\nOptions:");
        for p in params {
            let pname = unsafe { raw_str(p.name_ptr, p.name_len) };
            let ty_desc = unsafe { describe_type(p.ty) };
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

/// Async-signal-safe `SIGSEGV`/`SIGBUS` diagnostic handler with a 64 KiB
/// `sigaltstack` installed once at `baml_rt_main` startup (`NB-45`).
#[cfg(unix)]
mod crash_signal_handler {
    use std::{ffi::c_void, mem, ptr, sync::Once};

    const ALT_STACK_SIZE: usize = 64 * 1024;
    #[repr(C, align(16))]
    struct AltStackBuf([u8; ALT_STACK_SIZE]);
    static mut ALT_STACK_MEM: AltStackBuf = AltStackBuf([0; ALT_STACK_SIZE]);

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    unsafe extern "C" {
        fn backtrace(buffer: *mut *mut c_void, size: libc::c_int) -> libc::c_int;
        fn backtrace_symbols_fd(buffer: *const *mut c_void, size: libc::c_int, fd: libc::c_int);
    }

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
    fn push_bytes(buf: &mut [u8], pos: &mut usize, bytes: &[u8]) {
        let n = bytes.len().min(buf.len() - *pos);
        buf[*pos..*pos + n].copy_from_slice(&bytes[..n]);
        *pos += n;
    }

    #[inline]
    fn push_hex(buf: &mut [u8], pos: &mut usize, val: usize) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for shift in (0..mem::size_of::<usize>() * 2).rev() {
            push_bytes(buf, pos, &[HEX[(val >> (shift * 4)) & 0xF]]);
        }
    }

    unsafe extern "C" fn handle_crash_signal(
        sig: libc::c_int,
        info: *mut libc::siginfo_t,
        ucontext: *mut c_void,
    ) {
        let fault_addr = unsafe { siginfo_fault_addr(info) };
        let mut buf = [0u8; 192];
        let mut pos = 0usize;

        push_bytes(&mut buf, &mut pos, b"baml fatal signal ");
        #[allow(clippy::cast_sign_loss)]
        let mut s = sig.max(0) as u32;
        let mut dec = [0u8; 10];
        let mut d = 0usize;
        loop {
            #[allow(clippy::cast_possible_truncation)]
            {
                dec[d] = b'0' + (s % 10) as u8;
            }
            d += 1;
            s /= 10;
            if s == 0 {
                break;
            }
        }
        while d > 0 {
            d -= 1;
            push_bytes(&mut buf, &mut pos, &[dec[d]]);
        }
        push_bytes(
            &mut buf,
            &mut pos,
            match sig {
                libc::SIGSEGV => b" (SIGSEGV) fault_addr=0x",
                libc::SIGBUS => b" (SIGBUS) fault_addr=0x",
                _ => b" fault_addr=0x",
            },
        );
        push_hex(&mut buf, &mut pos, fault_addr);

        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        if !ucontext.is_null() {
            let uc = unsafe { &*ucontext.cast::<libc::ucontext_t>() };
            let gregs = &uc.uc_mcontext.gregs;
            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
            let (rip, rsp, rbp) = (
                gregs[libc::REG_RIP as usize] as usize,
                gregs[libc::REG_RSP as usize] as usize,
                gregs[libc::REG_RBP as usize] as usize,
            );
            push_bytes(&mut buf, &mut pos, b" rip=0x");
            push_hex(&mut buf, &mut pos, rip);
            push_bytes(&mut buf, &mut pos, b" rsp=0x");
            push_hex(&mut buf, &mut pos, rsp);
            push_bytes(&mut buf, &mut pos, b" rbp=0x");
            push_hex(&mut buf, &mut pos, rbp);
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
        let _ = ucontext;

        push_bytes(&mut buf, &mut pos, b"\n");

        unsafe {
            let _ = libc::write(2, buf.as_ptr().cast(), pos);
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
            {
                let mut frames: [*mut c_void; 32] = [ptr::null_mut(); 32];
                let n = backtrace(frames.as_mut_ptr(), 32);
                if n > 0 {
                    backtrace_symbols_fd(frames.as_ptr(), n, 2);
                }
            }
            libc::_exit(128 + sig);
        }
    }

    pub(super) fn install_once() {
        static INSTALLED: Once = Once::new();
        INSTALLED.call_once(|| unsafe {
            let alt = libc::stack_t {
                ss_sp: (&raw mut ALT_STACK_MEM.0).cast(),
                ss_size: ALT_STACK_SIZE,
                ss_flags: 0,
            };
            let _ = libc::sigaltstack(&raw const alt, ptr::null_mut());
            let mut act: libc::sigaction = mem::zeroed();
            act.sa_sigaction = handle_crash_signal as *const () as usize;
            act.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_RESETHAND;
            let _ = libc::sigaction(libc::SIGSEGV, &raw const act, ptr::null_mut());
            let _ = libc::sigaction(libc::SIGBUS, &raw const act, ptr::null_mut());
        });
    }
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
    crash_signal_handler::install_once();
    let mut args = Vec::new();
    if argc > 0 && !argv.is_null() {
        #[allow(clippy::cast_sign_loss)]
        let count = argc as usize;
        for i in 0..count {
            let ptr = unsafe { *argv.add(i) };
            if ptr.is_null() {
                args.push(String::new());
            } else {
                let s = unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned();
                args.push(s);
            }
        }
    }

    // Pass unlocked `Stdout`/`Stderr` handles (each write locks briefly and
    // releases) rather than holding `StdoutLock`/`StderrLock` on the main
    // thread across `Scheduler::run_root_task`, which would deadlock any
    // worker thread writing to stdout/stderr (e.g. `baml_rt_eprintln` or
    // `BAML_GC_STATS=1`).
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    unsafe {
        run_packed_cli(
            &args,
            export_table,
            pack_dispatch,
            stack_maps,
            unwind_table,
            init_fn,
            global_count,
            &mut stdout,
            &mut stderr,
        )
    }
}

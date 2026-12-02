//! Lean CLI `argv` dispatcher for `baml pack` standalone executables and C `main`.
//!
//! Reads the static [`ExportTable`] and [`PackDispatch`] tables emitted by
//! `baml_cranelift`, validates `EXPORT_TABLE_VERSION`, initializes the [`Mutator`]
//! and program globals, parses CLI flags / `--json-args` (rooting all parsed
//! arguments in place across GC while invoking custom BAML `FromJson` hooks),
//! calls the selected function's uniform [`baml_runtime_abi::TrampolineFn`],
//! and formats output or uncaught exceptions cleanly.

use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_int, c_void},
    io::Write,
    ptr,
};

use baml_runtime_abi::{
    exports::{
        EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, PACK_MODE_LIBRARY,
        PACK_MODE_SINGLE, PACK_MODE_SUBCOMMANDS, PackDispatch, ProgramInitFn, UnwindTable,
    },
    object::{TypeKind, TypeObject},
    value::{Value, tag},
};

use crate::{
    heap::StackMaps,
    json::{
        parse_enum_variant_str, parse_json_value, parse_serde_json_value, stringify_json_value,
    },
    mutator::Mutator,
    ops::{format_value_to_string, raw_str},
};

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
    let mut mutator = Mutator::new(global_count, maps, unwind_table);
    mutator.argv = args.to_vec();

    // Establish an upper stack bound for compiled frame-pointer walking.
    let stack_marker = 0usize;
    mutator.stack_base = (&raw const stack_marker) as usize;

    // 1. Run global package `$init` routine.
    if let Some(init) = init_fn {
        let m_ptr = ptr::from_mut(mutator.as_mut()).cast::<c_void>();
        unsafe { init(m_ptr) };
        mutator.clear_anchor();
        if let Some((exc, ctx)) = mutator.take_exception() {
            unsafe { report_exception(&mut mutator, "initialization failed", exc, ctx, stderr) };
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

    // 3. Parse CLI flags + optional `--json-args` (detecting `--help`/`-h` only in flag position).
    let params = if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(func.params_ptr, func.param_count) }
    };

    let mark = mutator.root_mark();
    let parsed_indices = match unsafe { parse_cli_arguments(&mut mutator, params, func_args) } {
        Ok(CliParseOutcome::HelpRequested) => {
            mutator.pop_roots_to(mark);
            unsafe { print_func_usage(prog_name, subcmd_label, func, stdout) };
            return 0;
        }
        Ok(CliParseOutcome::Args(indices)) => indices,
        Err(msg) => {
            mutator.pop_roots_to(mark);
            let _ = writeln!(stderr, "error: {msg}");
            return 2;
        }
    };

    // Materialize contiguous `call_args` buffer and register EVERY non-OMITTED slot
    // as an external Value root so Cheney GC updates `call_args` in place even if the
    // trampoline triggers GC before reading later arguments!
    let mut call_args: Vec<Value> = parsed_indices
        .iter()
        .map(|slot| match slot {
            Some(idx) => mutator.get_root(*idx),
            None => Value::OMITTED,
        })
        .collect();
    mutator.pop_roots_to(mark);

    let ext_mark = mutator.external_root_mark();
    let args_len = call_args.len();
    let base = call_args.as_mut_ptr();
    for i in 0..args_len {
        let slot_ptr = unsafe { base.add(i) };
        if unsafe { !(*slot_ptr).is_omitted() } {
            unsafe { mutator.push_external_value_root(slot_ptr) };
        }
    }

    let args_ptr = base.cast_const();
    let mut out = Value::NULL;
    let m_ptr = ptr::from_mut(mutator.as_mut()).cast::<c_void>();
    unsafe { (func.trampoline)(m_ptr, args_ptr, args_len, &raw mut out) };
    mutator.clear_anchor();
    mutator.pop_external_roots_to(ext_mark);
    drop(call_args);

    // 4. Check for uncaught exceptions.
    if let Some((exc, ctx)) = mutator.take_exception() {
        unsafe { report_exception(&mut mutator, "uncaught exception", exc, ctx, stderr) };
        return 1;
    }

    // 5. Format and write return value to stdout.
    if let Err(err) = unsafe { write_return_value(&mut mutator, out, func.return_ty, stdout) } {
        let _ = writeln!(stderr, "error: failed to format return value: {err}");
        return 1;
    }

    0
}

enum CliParseOutcome {
    HelpRequested,
    Args(Vec<Option<usize>>),
}

/// Returns `true` if `ty` is `bool` or `bool?` (`Optional` wrapping `Bool`).
unsafe fn is_bool_or_optional_bool(mut ty: *const TypeObject) -> bool {
    while !ty.is_null() {
        match unsafe { (*ty).kind } {
            TypeKind::Bool => return true,
            TypeKind::Optional if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } => {
                ty = unsafe { *(*ty).args_ptr };
            }
            _ => return false,
        }
    }
    false
}

unsafe fn parse_cli_arguments(
    mutator: &mut Mutator,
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
        // Help flags are only recognized in flag position (not when consumed as a value!).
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
                // Reject another `--flag` where a value was expected, while still
                // allowing negative numbers like `--x -5` and short strings like `--name -h`.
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

    // Parse each parameter in declaration order, immediately rooting every
    // non-omitted result in `mutator.root_values` so later custom `FromJson`
    // hooks triggering GC keep earlier arguments valid and relocated.
    let mut root_indices = Vec::with_capacity(params.len());
    for (idx, param) in params.iter().enumerate() {
        let name = unsafe { raw_str(param.name_ptr, param.name_len) };
        let val = if let Some(raw_val) = flag_values.get(&idx) {
            Some(
                unsafe { parse_cli_scalar_or_json(mutator, raw_val, param.ty) }
                    .map_err(|e| format!("invalid value for `--{name}`: {e}"))?,
            )
        } else if let Some(node) = json_obj.as_ref().and_then(|m| m.get(name)) {
            Some(
                unsafe { parse_serde_json_value(mutator, node, param.ty) }
                    .map_err(|e| format!("invalid value for parameter `{name}`: {e}"))?,
            )
        } else if param.has_default != 0 {
            None
        } else {
            return Err(format!("missing required parameter `--{name}`"));
        };
        let slot = val.map(|v| mutator.push_root(v));
        root_indices.push(slot);
    }

    Ok(CliParseOutcome::Args(root_indices))
}

/// Parses a raw CLI argument string directly for scalars/literals/enums (or via JSON for complex types).
unsafe fn parse_cli_scalar_or_json(
    mutator: &mut Mutator,
    raw: &str,
    ty: *const TypeObject,
) -> Result<Value, String> {
    if ty.is_null() {
        return Ok(mutator.alloc_string(raw));
    }
    match unsafe { (*ty).kind } {
        TypeKind::String => Ok(mutator.alloc_string(raw)),
        TypeKind::Null => {
            if raw == "null" {
                Ok(Value::NULL)
            } else {
                Err(format!("expected `null`, got `{raw}`"))
            }
        }
        TypeKind::Bool => match raw {
            "true" | "1" => Ok(Value::bool(true)),
            "false" | "0" => Ok(Value::bool(false)),
            _ => Err(format!("expected `true` or `false`, got `{raw}`")),
        },
        TypeKind::Int => raw
            .parse::<i64>()
            .map(Value::int)
            .map_err(|e| format!("expected integer: {e}")),
        TypeKind::Float => raw
            .parse::<f64>()
            .map(Value::float)
            .map_err(|e| format!("expected float: {e}")),
        TypeKind::LiteralString => {
            let lit_ptr = unsafe { (*ty).literal_payload as *const u8 };
            let lit_len = unsafe { (*ty).literal_tag };
            let expected = unsafe { raw_str(lit_ptr, lit_len) };
            if raw == expected {
                return Ok(mutator.alloc_string(raw));
            }
            unsafe { parse_json_value(mutator, raw, ty) }
        }
        TypeKind::Optional => {
            if raw == "null" {
                return Ok(Value::NULL);
            }
            let inner = if unsafe { (*ty).args_len > 0 && !(*ty).args_ptr.is_null() } {
                unsafe { *(*ty).args_ptr }
            } else {
                ptr::null()
            };
            unsafe { parse_cli_scalar_or_json(mutator, raw, inner) }
        }
        TypeKind::Enum => {
            let class = unsafe { (*ty).class };
            if !class.is_null() {
                if let Ok(v) = unsafe { parse_enum_variant_str(class, raw) } {
                    return Ok(v);
                }
            }
            unsafe { parse_json_value(mutator, raw, ty) }
        }
        TypeKind::Union => {
            // Try JSON parse first (handles numbers, booleans, objects, arrays, quoted strings);
            // if that fails, try matching bare scalar/enum/literal-string union members!
            if let Ok(v) = unsafe { parse_json_value(mutator, raw, ty) } {
                return Ok(v);
            }
            let _ = mutator.take_exception();
            let args_len = unsafe { (*ty).args_len };
            let args_ptr = unsafe { (*ty).args_ptr };
            if !args_ptr.is_null() {
                for i in 0..args_len {
                    let member = unsafe { *args_ptr.add(i) };
                    if let Ok(v) = unsafe { parse_cli_scalar_or_json(mutator, raw, member) } {
                        return Ok(v);
                    }
                    let _ = mutator.take_exception();
                }
            }
            Err(format!("value `{raw}` did not match any union variant"))
        }
        _ => unsafe { parse_json_value(mutator, raw, ty) },
    }
}

unsafe fn write_return_value(
    mutator: &mut Mutator,
    val: Value,
    return_ty: *const TypeObject,
    stdout: &mut dyn Write,
) -> Result<(), String> {
    match val.type_id() {
        tag::NULL => Ok(()),
        tag::BOOL | tag::INT | tag::FLOAT | tag::STRING | tag::STRING_SLICE => {
            let text = unsafe { format_value_to_string(mutator, val) }
                .ok_or_else(|| "failed to format scalar".to_string())?;
            writeln!(stdout, "{text}").map_err(|e| e.to_string())
        }
        _ => {
            let json = unsafe { stringify_json_value(mutator, val, return_ty)? };
            writeln!(stdout, "{json}").map_err(|e| e.to_string())
        }
    }
}

unsafe fn report_exception(
    mutator: &mut Mutator,
    label: &str,
    exc: Value,
    ctx: Value,
    stderr: &mut dyn Write,
) {
    // Root both `exc` and `ctx` before formatting `exc`, since a custom `to_string_fn`
    // on `exc` may allocate and trigger Cheney GC!
    let mark = mutator.root_mark();
    let r_exc = mutator.push_root(exc);
    let r_ctx = mutator.push_root(ctx);

    let cur_exc = mutator.get_root(r_exc);
    let msg = if let Some(s) = unsafe { format_value_to_string(mutator, cur_exc) } {
        s
    } else {
        let _ = mutator.take_exception();
        "<unprintable exception>".to_string()
    };
    let _ = writeln!(stderr, "error ({label}): {msg}");

    let cur_ctx = mutator.get_root(r_ctx);
    if !cur_ctx.is_null() {
        if let Some(ctx_str) = unsafe { format_value_to_string(mutator, cur_ctx) } {
            if !ctx_str.is_empty() {
                let _ = writeln!(stderr, "  {ctx_str}");
            }
        } else {
            let _ = mutator.take_exception();
        }
    }

    mutator.pop_roots_to(mark);
}

unsafe fn print_program_usage(
    prog_name: &str,
    targets: &[baml_runtime_abi::PackTarget],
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
    match unsafe { (*ty).kind } {
        TypeKind::Null => "null",
        TypeKind::Bool => "bool",
        TypeKind::Int => "int",
        TypeKind::Float => "float",
        TypeKind::String => "string",
        TypeKind::Bytes => "uint8array",
        TypeKind::Bigint => "bigint",
        TypeKind::Class => "json-object",
        TypeKind::Enum => "enum",
        TypeKind::Interface => "interface",
        TypeKind::Array => "json-array",
        TypeKind::Map => "json-map",
        TypeKind::Tuple => "json-tuple",
        TypeKind::Optional => "optional",
        TypeKind::Union => "union",
        TypeKind::LiteralInt
        | TypeKind::LiteralBool
        | TypeKind::LiteralString
        | TypeKind::LiteralFloat => "literal",
        TypeKind::Function => "function",
        TypeKind::Future => "future",
        TypeKind::Unknown => "json",
        TypeKind::Never => "never",
        TypeKind::Type => "type",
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

    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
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

#[cfg(all(not(test), feature = "entry"))]
mod c_main_entry {
    use std::ffi::{c_char, c_int, c_void};

    use baml_runtime_abi::exports::{ExportTable, PackDispatch, UnwindTable};

    use super::baml_rt_main;

    unsafe extern "C" {
        static baml_export_table: ExportTable;
        static baml_pack_dispatch: PackDispatch;
        static baml_stack_maps: usize;
        static baml_unwind_table: UnwindTable;
        static baml_global_count: usize;
        fn baml_program_init(mutator: *mut c_void);
    }

    /// Standard C `main` entrypoint for packed BAML executables linked against `libbaml_runtime.a`.
    #[unsafe(no_mangle)]
    #[allow(unreachable_pub)]
    pub unsafe extern "C" fn main(argc: c_int, argv: *const *const c_char) -> c_int {
        unsafe {
            baml_rt_main(
                argc,
                argv,
                &raw const baml_export_table,
                &raw const baml_pack_dispatch,
                &raw const baml_stack_maps,
                &raw const baml_unwind_table,
                Some(baml_program_init),
                baml_global_count,
            )
        }
    }
}

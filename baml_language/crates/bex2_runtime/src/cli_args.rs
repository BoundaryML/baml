//! Command-line rules shared by packed native executables (`cli_entry`) and
//! packed wasm modules (`embed`): target lookup, the argument scanner, how one
//! `--flag` value is read for its parameter type, and the help text.
//!
//! Everything here is plain computation. Decoding JSON may call BAML hooks,
//! which native code runs to completion and wasm resumes across turns, so each
//! side runs the [`CliStep::Json`] steps itself.

use std::fmt::Write as _;

use baml_type::{Literal, RealizedTy};
use bex2_abi::{
    ExportTable, ExportedFunc, ExportedParam, OSWorker, PACK_MODE_LIBRARY, PACK_MODE_SINGLE,
    PACK_MODE_SUBCOMMANDS, PackDispatch, PackTarget,
};
use bex2_heap_types::{EnumObject, TypeHead, TypeObject, Value, usize_from_u64};

use crate::{json::parse_enum_variant_str, ops::raw_str};

/// What the arguments of a packed program select.
pub enum CliTarget<'a> {
    /// Call `func` with `args`.
    Call {
        func: &'a ExportedFunc,
        subcommand: Option<&'a str>,
        args: &'a [String],
    },
    /// Print this program help (no trailing newline) and succeed.
    Help(String),
    /// A usage error.
    Error(String),
}

/// Picks the function that `args` (without the program name) calls.
///
/// # Safety
/// `dispatch` and `table` must be the static tables of one compiled program.
pub unsafe fn resolve_target<'a>(
    dispatch: &'a PackDispatch,
    table: &'a ExportTable,
    prog_name: &str,
    args: &'a [String],
) -> CliTarget<'a> {
    let targets: &[PackTarget] = if dispatch.target_count == 0 || dispatch.targets_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(
                dispatch.targets_ptr.get(),
                usize_from_u64(dispatch.target_count),
            )
        }
    };
    let funcs: &[ExportedFunc] = if table.func_count == 0 || table.funcs_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(table.funcs_ptr.get(), usize_from_u64(table.func_count))
        }
    };
    match dispatch.mode {
        PACK_MODE_LIBRARY => CliTarget::Error(format!(
            "`{prog_name}` was built as a library (no CLI entrypoint)"
        )),
        PACK_MODE_SINGLE => {
            let Some(target) = targets.first() else {
                return CliTarget::Error(format!("`{prog_name}` has no configured entry target"));
            };
            match funcs.get(usize_from_u64(target.func_index)) {
                Some(func) => CliTarget::Call {
                    func,
                    subcommand: None,
                    args,
                },
                None => CliTarget::Error(format!(
                    "invalid entry function index {}",
                    target.func_index
                )),
            }
        }
        PACK_MODE_SUBCOMMANDS => {
            let usage = || unsafe { program_usage(prog_name, targets, funcs) };
            let Some(sub) = args.first() else {
                return CliTarget::Help(usage());
            };
            if sub == "--help" || sub == "-h" {
                return CliTarget::Help(usage());
            }
            let matched = targets
                .iter()
                .map(|t| (t, unsafe { subcommand_name(t) }))
                .find(|(_, name)| name == sub);
            let Some((target, name)) = matched else {
                return CliTarget::Error(format!("unknown subcommand `{sub}`\n{}", usage()));
            };
            match funcs.get(usize_from_u64(target.func_index)) {
                Some(func) => CliTarget::Call {
                    func,
                    subcommand: Some(name),
                    args: &args[1..],
                },
                None => CliTarget::Error(format!("invalid function index {}", target.func_index)),
            }
        }
        other => CliTarget::Error(format!("unsupported pack dispatch mode `{other}`")),
    }
}

unsafe fn subcommand_name<'a>(target: &PackTarget) -> &'a str {
    unsafe {
        raw_str(
            target.subcommand_ptr.get(),
            usize_from_u64(target.subcommand_len),
        )
    }
}

/// The parameters of an exported function.
///
/// # Safety
/// `func` must point into a static export table.
pub(crate) unsafe fn exported_params<'a>(func: &ExportedFunc) -> &'a [ExportedParam] {
    if func.param_count == 0 || func.params_ptr.is_null() {
        &[]
    } else {
        unsafe {
            std::slice::from_raw_parts(func.params_ptr.get(), usize_from_u64(func.param_count))
        }
    }
}

pub(crate) fn param_name(param: &ExportedParam) -> &'static str {
    // SAFETY: export table strings are static UTF-8.
    unsafe { raw_str(param.name_ptr.get(), usize_from_u64(param.name_len)) }
}

/// The scanned arguments of one call.
pub(crate) enum CliScan {
    /// `--help` or `-h` came before any usage error.
    Help,
    Args {
        /// The text given for each parameter's flag.
        flags: Vec<Option<String>>,
        /// The text given for `--json-args`.
        json_args: Option<String>,
    },
}

/// Splits `args` into flag values, left to right: the first `--help` or usage
/// error wins.
pub(crate) fn scan_args(params: &[ExportedParam], args: &[String]) -> Result<CliScan, String> {
    let mut flags: Vec<Option<String>> = vec![None; params.len()];
    let mut json_args: Option<String> = None;
    // Parameterless targets own their argv, including --help and --json-args.
    let mut i = if params.is_empty() { args.len() } else { 0 };
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if arg == "--help" || arg == "-h" {
            return Ok(CliScan::Help);
        }
        let Some(body) = arg.strip_prefix("--") else {
            return Err(format!("unexpected positional argument `{arg}`"));
        };
        let (name, inline) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (body, None),
        };
        let next = args.get(i).filter(|v| !v.starts_with("--"));
        if name == "json-args" {
            if json_args.is_some() {
                return Err("duplicate `--json-args` option".to_string());
            }
            json_args = Some(if let Some(value) = inline {
                value.to_string()
            } else if let Some(value) = next {
                i += 1;
                value.clone()
            } else {
                return Err("missing JSON payload after `--json-args`".to_string());
            });
            continue;
        }
        let Some(idx) = params.iter().position(|p| param_name(p) == name) else {
            return Err(format!("unknown argument `--{name}`"));
        };
        let value = if let Some(value) = inline {
            value.to_string()
        } else if let Some(value) = next {
            i += 1;
            value.clone()
        } else if is_bool_or_optional_bool(params[idx].ty.get()) {
            "true".to_string()
        } else {
            return Err(format!("missing value for `--{name}`"));
        };
        if flags[idx].replace(value).is_some() {
            return Err(format!("duplicate argument `--{name}`"));
        }
    }
    Ok(CliScan::Args { flags, json_args })
}

/// Whether `args` ask for the help of `func`.
///
/// # Safety
/// `func` must point into a static export table.
pub unsafe fn requests_help(func: &ExportedFunc, args: &[String]) -> bool {
    matches!(
        scan_args(unsafe { exported_params(func) }, args),
        Ok(CliScan::Help)
    )
}

/// `ty` is `bool` or `bool | null`.
fn is_bool_or_optional_bool(ty: *const TypeObject) -> bool {
    fn check(ty: &RealizedTy<TypeHead>) -> bool {
        match ty {
            RealizedTy::Bool => true,
            RealizedTy::Union(members) => {
                let mut non_null = members.iter().filter(|m| !m.is_null());
                non_null.next().is_some_and(check) && non_null.next().is_none()
            }
            _ => false,
        }
    }
    // SAFETY: export table types are static.
    !ty.is_null() && check(unsafe { &(*ty).ty })
}

/// One way to read a flag's text.
pub(crate) enum CliStep<'t> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// The text itself.
    Text,
    /// The variant of this enum that the text names.
    Variant(TypeHead),
    /// The text is JSON for this type.
    Json(&'t RealizedTy<TypeHead>),
}

/// How to read a flag's text: the first step that succeeds gives the value.
pub(crate) struct CliValue<'t> {
    pub(crate) steps: Vec<CliStep<'t>>,
    /// The error when no step succeeds; `None` for the last step's own error.
    pub(crate) error: Option<String>,
}

/// How to read `raw` for a parameter of type `ty`.
///
/// # Safety
/// `ty` must be null or point to a type object that outlives `'t`.
pub(crate) unsafe fn plan_value<'t>(raw: &str, ty: *const TypeObject) -> CliValue<'t> {
    let mut steps = Vec::new();
    let error = if ty.is_null() {
        steps.push(CliStep::Text);
        None
    } else {
        push_steps(raw, unsafe { &(*ty).ty }, &mut steps)
    };
    CliValue { steps, error }
}

/// Adds the steps for `ty` and returns the error to use if they all fail.
fn push_steps<'t>(
    raw: &str,
    ty: &'t RealizedTy<TypeHead>,
    steps: &mut Vec<CliStep<'t>>,
) -> Option<String> {
    let scalar = match ty {
        RealizedTy::String => Ok(CliStep::Text),
        RealizedTy::Null if raw == "null" => Ok(CliStep::Null),
        RealizedTy::Null => Err(format!("expected `null`, got `{raw}`")),
        RealizedTy::Bool => match raw {
            "true" | "1" => Ok(CliStep::Bool(true)),
            "false" | "0" => Ok(CliStep::Bool(false)),
            _ => Err(format!("expected `true` or `false`, got `{raw}`")),
        },
        RealizedTy::Int => raw
            .parse()
            .map(CliStep::Int)
            .map_err(|e| format!("expected integer: {e}")),
        RealizedTy::Float => raw
            .parse()
            .map(CliStep::Float)
            .map_err(|e| format!("expected float: {e}")),
        RealizedTy::Literal(Literal::String(expected), _) if raw == expected => Ok(CliStep::Text),
        RealizedTy::Enum(head) => {
            steps.push(CliStep::Variant(*head));
            Ok(CliStep::Json(ty))
        }
        // Native refuses the bare name of a single-variant type and wants JSON.
        #[cfg(stackless)]
        RealizedTy::EnumVariant(head, name) if raw == name.as_str() => Ok(CliStep::Variant(*head)),
        RealizedTy::Union(members) => {
            if raw == "null" && members.iter().any(RealizedTy::is_null) {
                steps.push(CliStep::Null);
                return None;
            }
            steps.push(CliStep::Json(ty));
            for member in members.iter().filter(|m| !m.is_null()) {
                let _ = push_steps(raw, member, steps);
            }
            return Some(format!("value `{raw}` did not match any union variant"));
        }
        _ => Ok(CliStep::Json(ty)),
    };
    match scalar {
        Ok(step) => {
            steps.push(step);
            None
        }
        Err(error) => Some(error),
    }
}

impl CliStep<'_> {
    /// Runs the step on `raw`; `None` if the caller must decode JSON.
    pub(crate) fn value(&self, worker: &mut OSWorker, raw: &str) -> Option<Result<Value, String>> {
        Some(Ok(match self {
            Self::Null => Value::NULL,
            Self::Bool(b) => Value::boolean(*b),
            Self::Int(n) => Value::int(*n),
            Self::Float(f) => Value::float(*f),
            Self::Text => worker.alloc_string_val(raw),
            Self::Variant(head) => {
                // SAFETY: the head of an enum type declares an enum.
                let en = unsafe { head.declaration().cast::<EnumObject>() };
                return Some(unsafe { parse_enum_variant_str(en, raw, false) });
            }
            Self::Json(_) => return None,
        }))
    }
}

/// The type object of a [`CliStep::Json`] type planned for a parameter of type
/// `param_ty`.
///
/// # Safety
/// `param_ty` must be the pointer the step was planned with.
pub(crate) unsafe fn json_step_type(
    worker: &mut OSWorker,
    ty: &RealizedTy<TypeHead>,
    param_ty: *const TypeObject,
) -> *const TypeObject {
    if std::ptr::eq(ty, unsafe { &raw const (*param_ty).ty }) {
        return param_ty;
    }
    // Interned, so every type object a value can name lives until the
    // heap drops (`WorkerRuntimeHeader::type_template_cache` and `virtual_cache`
    // rely on it).
    worker
        .alloc_type(None, ty.clone())
        .addr()
        .as_ptr()
        .cast::<TypeObject>()
        .cast_const()
}

/// Help for a program with subcommands, without the trailing newline.
unsafe fn program_usage(prog_name: &str, targets: &[PackTarget], funcs: &[ExportedFunc]) -> String {
    let mut out = format!("Usage: {prog_name} <subcommand> [OPTIONS]\n\nSubcommands:\n");
    for t in targets {
        let sub = unsafe { subcommand_name(t) };
        let doc = funcs
            .get(usize_from_u64(t.func_index))
            .map_or("", |f| unsafe {
                raw_str(f.doc_ptr.get(), usize_from_u64(f.doc_len))
            });
        let _ = if doc.is_empty() {
            writeln!(out, "  {sub}")
        } else {
            writeln!(out, "  {sub:<20} {doc}")
        };
    }
    let _ = write!(
        out,
        "\nRun `{prog_name} <subcommand> --help` for parameter details."
    );
    out
}

/// Help for one exported function, without the trailing newline.
///
/// # Safety
/// `func` must point into a static export table.
pub unsafe fn func_usage(prog_name: &str, subcommand: Option<&str>, func: &ExportedFunc) -> String {
    let fname = unsafe { raw_str(func.name_ptr.get(), usize_from_u64(func.name_len)) };
    let doc = unsafe { raw_str(func.doc_ptr.get(), usize_from_u64(func.doc_len)) };
    let mut out = format!("Usage: {prog_name} ");
    if let Some(sub) = subcommand {
        let _ = write!(out, "{sub} ");
    }
    let _ = writeln!(out, "[OPTIONS]  (function: {fname})");
    if !doc.is_empty() {
        let _ = writeln!(out, "\n{doc}");
    }
    let params = unsafe { exported_params(func) };
    if !params.is_empty() {
        out.push_str("\nOptions:\n");
    }
    for p in params {
        let pname = param_name(p);
        let ty_desc = unsafe { describe_type(p.ty.get()) };
        let opt = if p.has_default != 0 {
            " [default]"
        } else {
            " (required)"
        };
        let _ = writeln!(out, "  --{pname} <{ty_desc}>{opt}");
    }
    out.push_str("  --json-args <JSON>   Pass all parameters as a JSON object\n");
    out.push_str("  -h, --help           Show this help message");
    out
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

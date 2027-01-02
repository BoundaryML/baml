class DemoDiagnostic {
    code: string,
    severity: string,
    phase: string?,
    headline: string,
    primary_label: string?,
    message: string,
    file: string?,
    span_start: int?,
    span_end: int?,
}

class FunctionSummary {
    name: string,
    signature: string,
}

class EvalResult {
    ok: bool,
    stage: string,
    value_json: string?,
    return_type: string?,
    functions: FunctionSummary[],
    diagnostics: DemoDiagnostic[],
    error_message: string?,
}

class HostInfo {
    runtime: string,
    compiler: string,
    note: string,
}

function info() -> HostInfo throws never {
    HostInfo {
        runtime: "bex2_wasm (WebAssembly)",
        compiler: "baml_wasm_compiler.wasm (sidecar)",
        note: "Mounted via reflect.Package.current()",
    }
}

function double(n: int) -> int throws never {
    n * 2
}

function eval_baml(source: string, entry: string = "main", args_json: string = "{}") -> EvalResult
    throws never
{
    let pkg = reflect.Package.compile({ "user.baml": source }, packages = {
        "host": reflect.Package.current(),
    }) catch (e) {
        borrow ce: reflect.errors.CompilationError => {
            own diags: DemoDiagnostic[] = [];
            for (own i = 0; i < ce.diagnostics.length(); i += 1) {
                borrow d = ce.diagnostics[i];
                let file = match (d.span) {
                    borrow s: reflect.Span => s.file,
                    null => null,
                };
                let span_start = match (d.span) {
                    borrow s: reflect.Span => s.start,
                    null => null,
                };
                let span_end = match (d.span) {
                    borrow s: reflect.Span => s.end,
                    null => null,
                };
                diags.push(DemoDiagnostic {
                    code: d.code,
                    severity: d.severity,
                    phase: d.phase,
                    headline: d.headline,
                    primary_label: d.primary_label,
                    message: d.message,
                    file: file,
                    span_start: span_start,
                    span_end: span_end,
                });
            }
            return EvalResult {
                ok: false,
                stage: "compile",
                value_json: null,
                return_type: null,
                functions: [],
                diagnostics: own diags,
                error_message: ce.message,
            };
        },
        borrow other => {
            return EvalResult {
                ok: false,
                stage: "init",
                value_json: null,
                return_type: null,
                functions: [],
                diagnostics: [],
                error_message: reflect._render_cause(other),
            };
        },
    };

    let fn_map = pkg.functions();
    own functions: FunctionSummary[] = [];
    for (let k in fn_map.keys()) {
        functions.push(FunctionSummary {
            name: k,
            signature: fn_map[k].to_string(),
        });
    }

    let target_name = if (entry.includes(".")) {
        entry
    } else {
        "root." + entry
    };
    let fn_val = pkg.get_function<reflect.SharedFunction>(target_name) catch (e) {
        borrow nf: reflect.errors.NotFound => {
            return EvalResult {
                ok: false,
                stage: "lookup",
                value_json: null,
                return_type: null,
                functions: own functions,
                diagnostics: [],
                error_message: nf.message,
            };
        },
        borrow ce: reflect.errors.CompilationError => {
            return EvalResult {
                ok: false,
                stage: "lookup",
                value_json: null,
                return_type: null,
                functions: own functions,
                diagnostics: [],
                error_message: ce.message,
            };
        },
    };

    let sig = reflect.signature(fn_val);
    let return_type = sig.returns.to_string();

    own parsed_args = baml.json.parse(args_json) catch (e) {
        borrow pe: baml.json.ParseError => {
            return EvalResult {
                ok: false,
                stage: "args",
                value_json: null,
                return_type: return_type,
                functions: own functions,
                diagnostics: [],
                error_message: "Invalid args JSON: " + pe.message,
            };
        },
    };
    own param_types: map<string, reflect.Type> = {};
    for (own i = 0; i < sig.args.length(); i += 1) {
        borrow p = sig.args[i];
        param_types[p.name] = p.type;
    }
    for (let opt_name in sig.opts.keys()) {
        param_types[opt_name] = sig.opts[opt_name].type;
    }
    own call_args: map<string, unknown> = {};
    match (parsed_args) {
        borrow obj: map<string, baml.json.json> => {
            for (let key in obj.keys()) {
                borrow val = obj[key];
                if (param_types.has(key)) {
                    let type T = param_types[key];
                    call_args[key] = baml.json.to<T>(val) catch (_) {
                        _ => val.clone(),
                    };
                } else {
                    call_args[key] = val.clone();
                }
            }
        },
        _ => {
            return EvalResult {
                ok: false,
                stage: "args",
                value_json: null,
                return_type: return_type,
                functions: own functions,
                diagnostics: [],
                error_message: "Args JSON must be an object (e.g. {})",
            };
        },
    }

    let result = fn_val.call_dynamic(own call_args) catch (e) {
        borrow err => {
            return EvalResult {
                ok: false,
                stage: "runtime",
                value_json: null,
                return_type: return_type,
                functions: own functions,
                diagnostics: [],
                error_message: reflect._render_cause(err),
            };
        },
    };

    let rendered = baml.json.stringify(result, indent = 2) catch (_) {
        _ => baml.json.stringify(reflect._render_cause(result)) catch (_) {
            _ => "\"<unprintable>\"",
        },
    };

    EvalResult {
        ok: true,
        stage: "ok",
        value_json: rendered,
        return_type: return_type,
        functions: own functions,
        diagnostics: [],
        error_message: null,
    }
}

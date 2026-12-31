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
    own pkg = reflect.Package.compile({ "user.baml": source }, packages = {
        "host": reflect.Package.current(),
    }) catch (e) {
        own ce: reflect.errors.CompilationError => {
            own diags: DemoDiagnostic[] = [];
            for (own i = 0; i < ce.diagnostics.length(); i += 1) {
                own d = ce.diagnostics[i];
                own file = match (d.span) {
                    own s: reflect.Span => s.file,
                    null => null,
                };
                own span_start = match (d.span) {
                    own s: reflect.Span => s.start,
                    null => null,
                };
                own span_end = match (d.span) {
                    own s: reflect.Span => s.end,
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
                diagnostics: diags,
                error_message: ce.message,
            };
        },
        own other => {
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

    own fn_map = pkg.functions();
    own functions: FunctionSummary[] = [];
    for (own i = 0; i < fn_map.length(); i += 1) {
        match (fn_map._entry_at(i)) {
            null => {},
            own pair => {
                functions.push(FunctionSummary {
                    name: pair.0,
                    signature: pair.1.to_string(),
                });
            },
        }
    }

    own target_name = if (entry.includes(".")) {
        entry
    } else {
        "root." + entry
    };
    own fn_val = pkg.get_function<reflect.AnyFunction>(target_name) catch (e) {
        own nf: reflect.errors.NotFound => {
            return EvalResult {
                ok: false,
                stage: "lookup",
                value_json: null,
                return_type: null,
                functions: functions,
                diagnostics: [],
                error_message: nf.message,
            };
        },
        own ce: reflect.errors.CompilationError => {
            return EvalResult {
                ok: false,
                stage: "lookup",
                value_json: null,
                return_type: null,
                functions: functions,
                diagnostics: [],
                error_message: ce.message,
            };
        },
    };

    own sig = reflect.signature(fn_val);
    own return_type = sig.returns.to_string();

    own parsed_args = baml.json.parse(args_json) catch (e) {
        own pe: baml.json.ParseError => {
            return EvalResult {
                ok: false,
                stage: "args",
                value_json: null,
                return_type: return_type,
                functions: functions,
                diagnostics: [],
                error_message: "Invalid args JSON: " + pe.message,
            };
        },
    };
    own param_types: map<string, reflect.Type> = {};
    for (own i = 0; i < sig.args.length(); i += 1) {
        own p = sig.args[i];
        param_types[p.name] = p.type;
    }
    for (own i = 0; i < sig.opts.length(); i += 1) {
        match (sig.opts._entry_at(i)) {
            null => {},
            own opt_kv => {
                param_types[opt_kv.0] = opt_kv.1.type;
            },
        }
    }
    own call_args: map<string, unknown> = {};
    match (parsed_args) {
        own obj: map<string, baml.json.json> => {
            for (own i = 0; i < obj.length(); i += 1) {
                match (obj._entry_at(i)) {
                    null => {},
                    own kv => {
                        if (param_types.has(kv.0)) {
                            type T = param_types[kv.0];
                            call_args[kv.0] = baml.json.to<T>(kv.1) catch (_) {
                                _ => kv.1,
                            };
                        } else {
                            call_args[kv.0] = kv.1;
                        }
                    },
                }
            }
        },
        _ => {
            return EvalResult {
                ok: false,
                stage: "args",
                value_json: null,
                return_type: return_type,
                functions: functions,
                diagnostics: [],
                error_message: "Args JSON must be an object (e.g. {})",
            };
        },
    }

    own result = reflect.call_any(fn_val, call_args) catch (e) {
        own err => {
            return EvalResult {
                ok: false,
                stage: "runtime",
                value_json: null,
                return_type: return_type,
                functions: functions,
                diagnostics: [],
                error_message: reflect._render_cause(err),
            };
        },
    };

    own rendered = baml.json.stringify(result, indent = 2) catch (_) {
        _ => baml.json.stringify(reflect._render_cause(result)) catch (_) {
            _ => "\"<unprintable>\"",
        },
    };

    EvalResult {
        ok: true,
        stage: "ok",
        value_json: rendered,
        return_type: return_type,
        functions: functions,
        diagnostics: [],
        error_message: null,
    }
}

enum ErrorMode {
    Report,
    Raise,
}

class Tool {
    name: string,
    description: string,
    input_schema: map<string, unknown>,
    handler: reflect.AnyFunction?,
    raw_handler: ((map<string, unknown>) -> string throws unknown)?,
    on_error: ErrorMode?,

    function call(self, args: map<string, unknown>) -> string {
        if let rh: (map<string, unknown>) -> string throws unknown = self.raw_handler {
            return rh(args);
        }
        if let h: reflect.AnyFunction = self.handler {
            let value = reflect.call_any(h, _typed_arguments(self.name, h, args)) catch (e) {
                let bad: reflect.InvalidArgumentError => {
                    throw baml.errors.InvalidArgument {
                        message: `invalid arguments for ${self.name}: ${bad.to_string()}`,
                    };
                },
            };
            baml.json.stringify(value)
        } else {
            throw baml.errors.InvalidArgument {
                message: `tool ${self.name} has no handler`,
            };
        }
    }
}

function _typed_arguments(
    tool: string,
    handler: reflect.AnyFunction,
    args: map<string, unknown>,
) -> map<string, unknown> throws baml.errors.InvalidArgument {
    let sig = reflect.signature(handler);
    let fields: map<string, reflect.TypeView | reflect.WithMeta<reflect.Type>> = {};
    let sent: map<string, baml.json.json> = {};
    for (let param in sig.args.concat(sig.opts.values().collect())) {
        if (!args.has(param.name)) {
            continue;
        }
        if let value: baml.json.json = args.get(param.name) {
            let type Declared = param.type;
            if (!(value is Declared) || baml.sap._reads_shapes<Declared>()) {
                let _ = fields.set(param.name, param.type);
                let _ = sent.set(param.name, value);
            }
        }
    }
    if (fields.length() == 0) {
        return args;
    }
    let parameters = reflect.Class.new("Arguments", fields) catch (e) {
        reflect.errors.CompilationError => {
            throw baml.errors.InvalidArgument {
                message: `invalid arguments for ${tool}: ${e.message}`,
            };
        },
    };
    let type Arguments = parameters;
    let aligned = baml.sap.coerce<Arguments>(sent) catch (e) {
        baml.errors.ParseError => {
            throw baml.errors.InvalidArgument {
                message: `invalid arguments for ${tool}: ${e.message.slice(0, 1000)}`,
            };
        },
    };
    let typed: map<string, unknown> = {};
    for (let (let name, let entry_value) in args.entries()) {
        let _ = typed.set(name, entry_value);
    }
    for (let name in fields.keys()) {
        let value = reflect.Class.get_field<unknown>(aligned, name) catch (e) {
            reflect.errors.CompilationError => {
                baml.sys.panic(`the aligned arguments of ${tool} have no field ${name}`)
            },
        };
        let _ = typed.set(name, value);
    }
    typed
}

function tool(
    handler: reflect.AnyFunction,
    name: string? = null,
    description: string? = null,
    on_error: ErrorMode? = null,
) -> Tool {
    let sig = reflect.signature(handler);
    let resolved_name = name ?? sig.name;
    if let n: string = resolved_name {
        if (n == "__baml_return_output") {
            throw baml.errors.InvalidArgument {
                message: "the tool name __baml_return_output is reserved",
            };
        }
        Tool {
            name: n,
            description: description ?? sig.docstring ?? "",
            input_schema: root.internal._schema_for_signature(handler),
            handler: handler,
            raw_handler: null,
            on_error: on_error,
        }
    } else {
        throw baml.errors.InvalidArgument {
            message: "anonymous tool needs a name",
        };
    }
}

function raw_tool(
    name: string,
    description: string,
    input_schema: map<string, unknown>,
    handler: (map<string, unknown>) -> string throws unknown,
    on_error: ErrorMode? = null,
) -> Tool {
    if (name == "__baml_return_output") {
        throw baml.errors.InvalidArgument {
            message: "the tool name __baml_return_output is reserved",
        };
    }
    Tool {
        name: name,
        description: description,
        input_schema: input_schema,
        handler: null,
        raw_handler: handler,
        on_error: on_error,
    }
}

class Toolbox {
    entries: Tool[],

    function new(tools: Tool[]) -> Toolbox {
        let names: string[] = [];
        for (let t in tools) {
            if (names.includes(t.name)) {
                throw baml.errors.InvalidArgument {
                    message: `duplicate tool name: ${t.name}`,
                };
            }
            names.push(t.name);
        }
        Toolbox { entries: tools }
    }

    function list(self) -> Tool[] {
        self.entries
    }

    function get(self, name: string) -> Tool? {
        self.entries.find((t) -> { t.name == name })
    }

    function is_empty(self) -> bool {
        self.entries.length() == 0
    }
}

enum ErrorMode {
    Report, // the failure becomes the call's result; the model adapts
    Raise, // the failure is journaled, then the run throws root.errors.ToolFailedError
}

class Tool {
    name: string,
    description: string,
    input_schema: map<string, unknown>,
    handler: reflect.AnyFunction?, // signature-derived dispatch; null for raw tools
    // Dynamic-source dispatch: the handler receives the validated-by-schema
    // argument map as one value. Set by raw_tool() when the schema does not
    // derive from a BAML signature (MCP servers, OpenAPI specs).
    raw_handler: ((map<string, unknown>) -> string throws unknown)?,
    on_error: ErrorMode?, // null: inherit the run's tool_errors mode

    /// The total boundary around one call. A throw here is the tool's
    /// failure, not the run's.
    ///
    /// A raw tool (`raw_tool`) hands the argument map straight to its
    /// `raw_handler` and returns that string as-is. A schema-derived tool
    /// aligns a model's arguments to its handler's parameters
    /// (`_typed_arguments`), dispatches through reflection, which validates
    /// them, and JSON-serializes the result.
    function call(self, own args: map<string, unknown>) -> string {
        if borrow rh: (map<string, unknown>) -> string throws unknown = self.raw_handler {
            return rh(args);
        }
        match (self.handler) {
            borrow h: reflect.SharedFunction => {
                own value = h.call_dynamic(own _typed_arguments(self.name, h, own args)) catch (e) {
                    borrow bad: reflect.InvalidArgumentError => {
                        throw baml.errors.InvalidArgument {
                            message: `invalid arguments for ${self.name}: ${bad.to_string()}`,
                        };
                    },
                };
                baml.json.stringify(value)
            },
            null => {
                throw baml.errors.InvalidArgument {
                    message: `tool ${self.name} has no handler`,
                };
            },
            _ => {
                throw baml.errors.InvalidArgument {
                    message: `tool ${self.name} handler must be a shared function`,
                };
            },
        }
    }
}

/// (internal) The arguments of a tool call as `call_dynamic` takes them.
///
/// A provider hands over a model's arguments as parsed JSON: a class is a
/// map, an enum a string, a list a list of json. `call_dynamic` takes
/// values of the parameter types, and the only JSON values that are such
/// values are the scalars. So the parameters that were sent JSON are read as
/// the fields of one class, the JSON is aligned to that class as any other
/// model output is (`sap.coerce`), and the fields of the result are
/// the arguments.
///
/// An argument passes as it arrived when it names no parameter, and when it is
/// already a value of its parameter's type: that is what BAML code passes when
/// it calls a tool itself, and it is every value of an `unknown` parameter.
/// `call_dynamic` judges every argument that passed. One exception: when a
/// model writes part of the parameter's type as a `sap.FromLlmOutput` shape,
/// its JSON is always aligned, so it reads as `sap.parse` reads it. For
/// `at: baml.time.Instant | string`, the string `"2026-01-01T00:00:00Z"` is
/// an `Instant`, not a string.
function _typed_arguments(
    tool: string,
    handler: reflect.AnyFunction,
    own args: map<string, unknown>,
) -> map<string, unknown> throws baml.errors.InvalidArgument {
    own sig = reflect.signature(handler);
    borrow mut coerce_param = (param: reflect.Arg) -> void
        throws baml.errors.InvalidArgument
        |mut args|
    {
        if (!args.has(param.name)) {
            return;
        }
        own maybe_coerced: unknown = null;
        own did_coerce = false;
        if borrow value: baml.json.json = args.get(param.name) {
            let type Declared = param.type;
            if (!(value is Declared) || sap._reads_shapes<Declared>()) {
                maybe_coerced = sap.coerce<Declared>(value) catch (e) {
                    baml.errors.ParseError => {
                        // The text goes back to the model, and it quotes the value that
                        // did not align, whatever its size.
                        throw baml.errors.InvalidArgument {
                            message: `invalid arguments for ${tool}: ${e.message.slice(0, 1000)}`,
                        };
                    },
                };
                did_coerce = true;
            }
        }
        if (did_coerce) {
            own _ = args.set(param.name, own maybe_coerced);
        }
    };
    for (borrow param in sig.args) {
        coerce_param(param);
    }
    for (own k in sig.opts.keys()) {
        if borrow param: reflect.Arg = sig.opts.get(k) {
            coerce_param(param);
        }
    }
    args
}

/// The explicit constructor. `tools: [f]` normalizes through this.
function tool(
    own handler: reflect.AnyFunction,
    name: string? = null,
    description: string? = null,
    on_error: ErrorMode? = null,
) -> Tool {
    own sig = reflect.signature(handler);
    own resolved_name = name ?? sig.name;
    if own n: string = resolved_name {
        if (n == "__baml_return_output") {
            throw baml.errors.InvalidArgument {
                message: "the tool name __baml_return_output is reserved",
            };
        }
        own input_schema = root.internal._schema_for_signature(handler);
        Tool {
            name: n,
            description: description ?? sig.docstring ?? "",
            input_schema: own input_schema,
            handler: own handler,
            raw_handler: null,
            on_error: on_error,
        }
    } else {
        throw baml.errors.InvalidArgument {
            message: "anonymous tool needs a name",
        };
    }
}

/// The constructor for tools whose schema does not derive from a BAML
/// signature: the caller supplies the JSON Schema and a handler over the raw
/// argument map. This is how dynamic tool sources (MCP servers) become
/// ordinary tools.
function raw_tool(
    name: string,
    description: string,
    own input_schema: map<string, unknown>,
    own handler: (map<string, unknown>) -> string throws unknown,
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
        input_schema: own input_schema,
        handler: null,
        raw_handler: own handler,
        on_error: on_error,
    }
}

class Toolbox {
    entries: Tool[],

    implements baml.Clone {
        function clone(self) -> Self throws never {
            Toolbox {
                entries: self.entries._slice_raw(0, self.entries.length()),
            }
        }
    }

    /// Rejects duplicate names, so a toolbox is well-formed on construction.
    function new(own tools: Tool[]) -> Toolbox {
        own names: string[] = [];
        for (borrow t in tools) {
            if (names.includes(t.name)) {
                throw baml.errors.InvalidArgument {
                    message: `duplicate tool name: ${t.name}`,
                };
            }
            names.push(t.name);
        }
        Toolbox { entries: own tools }
    }

    function list(self) -> Tool[] lends { self } {
        lend self.entries
    }

    function get(self, name: string) -> Tool? lends { self } {
        own i = 0;
        own n = self.entries.length();
        while (i < n) {
            if (self.entries[i].name == name) {
                lend self.entries[i];
            }
            i += 1;
        }
        lend null
    }

    function is_empty(self) -> bool {
        self.entries.length() == 0
    }
}

//! Public Schema-Aligned Parsing (SAP) exposes the same coercion used by BAML's
//! built-in LLM path to BAML-authored providers. The cache and no-yield marker
//! below are parser implementation details shared by ordinary SAP and
//! `ai.stream.Stream`; they are not prompt or transport concepts.

/// (internal) Tag of a node in the jsonish syntax tree returned by `_jsonish_parse`.
enum _JsonishKind {
    String,
    Number,
    Bool,
    Null,
    Object,
    Array,
    Markdown,
    FixedJson,
    AnyOf,
    Error,
}

/// (internal) One node in the jsonish syntax tree produced by `_jsonish_parse`
/// or lifted from an already-parsed `baml.json.json` value.
class _JsonishValue {
    /// Unique per-tree node identifier used for cycle detection without pointer identity.
    id: int,
    kind: _JsonishKind,
    complete: bool,
    /// String content (String), decimal text (Number), fence tag (Markdown),
    /// raw source text (AnyOf), or error message (Error).
    text: string,
    bool_val: bool,
    fix_count: int,
    /// Ordered keys for `Object` nodes (parallel with `items`).
    keys: string[],
    /// Child values (`Object` values, `Array` elements, `Markdown`/`FixedJson` inner, `AnyOf` choices).
    items: _JsonishValue[],
}

/// (internal) Parses raw LLM output text into a jsonish syntax tree.
//rust:allow_object_writes
rust function _jsonish_parse(text: string, is_done: bool) -> _JsonishValue throws never

/// (internal) Strips diacritics and expands common European ligatures for fuzzy matching.
rust function _remove_accents(s: string) -> string throws never

/// (internal) Cached type model used by incremental schema-aligned parsing.
class _ParseCache<T> {
    _model: ReadOnly<_ParseModel>,

    /// (internal) Final SAP operation shared by streams and public SAP.
    function _parse_final(self, json: string) -> T throws baml.errors.LlmClient {
        match (
            _parse_text_with_model(self._model, json, true) catch (e) {
                baml.errors.LlmClient => {
                    throw e;
                },
            }
        ) {
            let _: _NoYield => {
                throw baml.errors.LlmClient {
                    message: "SAP parse returned no value when complete",
                };
            },
            let v: T => v,
            _ => {
                baml.sys.panic(
                    `internal SAP error: final parse produced a value not matching ${self._model.target.to_string()}`,
                )
            },
        }
    }

    /// (internal) Partial SAP operation used by `ai.stream.Stream`.
    function _parse_partial(self, json: string) -> T | _NoYield throws baml.errors.LlmClient {
        match (
            _parse_text_with_model(self._model, json, false) catch (e) {
                baml.errors.LlmClient => {
                    throw e;
                },
            }
        ) {
            let ny: _NoYield => ny,
            let v: T => v,
            _ => {
                baml.sys.panic(
                    `internal SAP error: partial parse produced a value not matching ${self._model.target.to_string()}`,
                )
            },
        }
    }
}

/// (internal) sentinel returned when an incremental parse needs more text.
class _NoYield {}

/// (internal) A shape value that `from_llm_output` refused, with the message
/// it threw. The parser then reads the text as if the type could not hold
/// that value: a union tries its next member.
class _Rejected {
    message: string,

    /// (internal) Builds a `T` from the shape value the parser read, or says
    /// why `T` refused it. A panic in `from_llm_output` is a bug, not a
    /// refusal, so it propagates.
    function _build<T extends FromLlmOutput>(shape: T.Shape) -> T | _Rejected throws never {
        T.from_llm_output(shape) catch (e) {
            baml.json.DecodeError => _Rejected { message: e.message },
        }
    }
}

/// (internal) Builds a parse cache for `T`, or throws `ParseError` for a `T`
/// the parser cannot model.
function _new_parse_cache<T>() -> _ParseCache<T> throws baml.errors.ParseError {
    let model = _build_model(reflect.Type.of<T>());
    _ParseCache<T> { _model: model }
}

/// (internal) Whether a model writes some part of `T` as a
/// `sap.FromLlmOutput` shape. Then JSON that is already a value of `T` may
/// still read as another one: for `baml.time.Instant | string`, the string
/// `"2026-01-01T00:00:00Z"` reads as an `Instant`.
function _reads_shapes<T>() -> bool throws never {
    let model = _build_model(reflect.Type.of<T>()) catch (_) {
        baml.errors.ParseError => {
            return false;
        },
    };
    model.has_shapes
}

/// Parse an LLM's raw text output into `T` with Schema-Aligned Parsing.
///
/// A union member with no JSON form or no values is never the result:
/// `parse<uint8array | string>` reads a string.
///
/// A type that implements `sap.FromLlmOutput` is read as its `Shape`, and
/// its `from_llm_output` builds it from the value read. When
/// `from_llm_output` throws, the value does not fit that type: a union tries
/// its next member.
///
/// # Throws
/// - `baml.errors.ParseError` if parsing fails, if `from_llm_output` throws
///   for a value no other member of a union takes (the message carries what
///   it threw), or if the parser cannot model `T`: `unknown`, or a type with
///   no JSON form or no values, such as `uint8array`, `never`, or a class
///   that requires one.
function parse<T>(text: string) -> T throws baml.errors.ParseError {
    let cache = _new_parse_cache<T>();
    cache._parse_final(text) catch (_) {
        baml.errors.LlmClient { message } => {
            throw baml.errors.ParseError { message: message };
        },
    }
}

/// Parse against a runtime `type` value when the schema is data rather than a
/// lexical type parameter. Narrow the returned `unknown` at the call site.
///
/// It is generally recommended to use `sap.parse` instead.
function parse_type(t: reflect.Type, text: string) -> unknown throws baml.errors.ParseError {
    let type T = t;
    parse<T>(text)
}

/// Coerce an already-parsed JSON value into `T`: Schema-Aligned Parsing
/// without its text stage.
///
/// `parse` first finds and repairs the JSON in a model's text, then aligns it
/// to `T`. A value that arrives parsed, such as the arguments of a tool call,
/// needs only the second step. The alignment is the same: fields and variants
/// are read under the names the output format shows, a `@skip` field is not
/// read, and a type that implements `sap.FromLlmOutput` is read as its
/// `Shape` and built by its `from_llm_output`.
///
/// A union member with no JSON form or no values is dropped:
/// `coerce<uint8array | string>` reads a string, and an optional field of
/// such a type is only `null`.
///
/// # Throws
/// - `baml.errors.ParseError` if `value` does not align to `T`, if
///   `from_llm_output` throws for a value no other member of a union takes
///   (the message carries what it threw), or if the parser cannot model `T`.
///   The message names where the value that does not align is, as
///   `baml.json` decoding does: `... at .meeting.at`. The parser cannot model
///   `unknown`, a type with no JSON form or no values, such as `uint8array`,
///   `never` or a function, a type that requires one of those, and a class
///   with a `@skip` field whose type has no value to fill in.
function coerce<T>(value: baml.json.json) -> T throws baml.errors.ParseError {
    let model = _build_model(reflect.Type.of<T>());
    let tree = _json_to_jsonish(value);
    match (_coerce_with_model(model, tree)) {
        let v: T => v,
        _ => {
            baml.sys.panic(
                `internal SAP error: coerce produced a value not matching ${model.target.to_string()}`,
            )
        },
    }
}

/// (internal) Sequential node ID counter for lifting `baml.json.json` to `_JsonishValue`.
class _IdGen {
    next: int,

    function alloc(mut self) -> int throws never {
        let id = self.next;
        self.next += 1;
        id
    }
}

/// (internal) Converts an already-parsed `baml.json.json` into a complete `_JsonishValue` tree.
function _json_to_jsonish(root_val: baml.json.json) -> _JsonishValue throws baml.errors.ParseError {
    let gen = _IdGen { next: 0 };
    _json_to_jsonish_rec(root_val, root_val, "", 0, mut gen)
}

function _json_to_jsonish_rec(
    root_val: baml.json.json,
    val: baml.json.json,
    path: string,
    depth: int,
    mut gen: _IdGen,
) -> _JsonishValue throws baml.errors.ParseError {
    if (depth > 256) {
        // Check for a cycle via `baml.json.stringify`, which reports the exact cycle path.
        let _ = baml.json.stringify(root_val) catch (e) {
            baml.json.SerializationError => {
                let msg = if (
                    e.message == "value contains itself, so it has no JSON form"
                        || e.message.includes("cyclic")
                ) {
                    "cyclic json value: the document contains itself"
                } else {
                    e.message
                };
                let loc = if (e.path.is_empty()) {
                    ""
                } else {
                    `, at \`${e.path}\``
                };
                throw baml.errors.ParseError {
                    message: `schema-aligned parsing cannot read this value: ${msg}${loc}`,
                };
            },
        };
        throw baml.errors.ParseError {
            message: "schema-aligned parsing cannot read this value: nesting depth exceeded",
        };
    }
    match (val) {
        null => _JsonishValue {
            id: gen.alloc(),
            kind: _JsonishKind.Null,
            complete: true,
            text: "",
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        },
        let b: bool => _JsonishValue {
            id: gen.alloc(),
            kind: _JsonishKind.Bool,
            complete: true,
            text: "",
            bool_val: b,
            fix_count: 0,
            keys: [],
            items: [],
        },
        let i: int => _JsonishValue {
            id: gen.alloc(),
            kind: _JsonishKind.Number,
            complete: true,
            text: i.to_string(),
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        },
        let bi: bigint => _JsonishValue {
            id: gen.alloc(),
            kind: _JsonishKind.Number,
            complete: true,
            text: bi.to_string(),
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        },
        let f: float => {
            if (!f.is_finite()) {
                let label = if (f.is_nan()) {
                    "NaN"
                } else if (f > 0.0) {
                    "inf"
                } else {
                    "-inf"
                };
                let loc = if (path.is_empty()) {
                    ""
                } else {
                    `, at \`${path}\``
                };
                throw baml.errors.ParseError {
                    message: `schema-aligned parsing cannot read this value: ${label} has no JSON form: a JSON number is finite${loc}`,
                };
            }
            let s = f.to_string();
            let num_text = if (!s.includes(".") && !s.includes("e") && !s.includes("E")) {
                s + ".0"
            } else {
                s
            };
            _JsonishValue {
                id: gen.alloc(),
                kind: _JsonishKind.Number,
                complete: true,
                text: num_text,
                bool_val: false,
                fix_count: 0,
                keys: [],
                items: [],
            }
        },
        let s: string => _JsonishValue {
            id: gen.alloc(),
            kind: _JsonishKind.String,
            complete: true,
            text: s,
            bool_val: false,
            fix_count: 0,
            keys: [],
            items: [],
        },
        let arr: baml.json.json[] => {
            let items: _JsonishValue[] = [];
            let i = 0;
            while (i < arr.length()) {
                items.push(
                    _json_to_jsonish_rec(root_val, arr[i], `${path}[${i}]`, depth + 1, mut gen),
                );
                i += 1;
            }
            _JsonishValue {
                id: gen.alloc(),
                kind: _JsonishKind.Array,
                complete: true,
                text: "",
                bool_val: false,
                fix_count: 0,
                keys: [],
                items: items,
            }
        },
        let obj: map<string, baml.json.json> => {
            let keys: string[] = [];
            let items: _JsonishValue[] = [];
            for (let (let k, let v) in obj.entries()) {
                let escaped = baml.json.stringify(k) catch (_) {
                    _ => `"${k}"`,
                };
                keys.push(k);
                items.push(
                    _json_to_jsonish_rec(root_val, v, `${path}[${escaped}]`, depth + 1, mut gen),
                );
            }
            _JsonishValue {
                id: gen.alloc(),
                kind: _JsonishKind.Object,
                complete: true,
                text: "",
                bool_val: false,
                fix_count: 0,
                keys: keys,
                items: items,
            }
        },
    }
}

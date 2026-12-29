//! Code that runs while a program is compiled.
//!
//! The compiler turns the `comptime` parts of a function into a program that
//! writes the function out again, piece by piece, and runs it. What is left of
//! the function is compiled in its place.

/// Stops the compilation with `message`, at the call.
///
/// In a function that `comptime` code calls, the error is where the `comptime`
/// code is. It can be called by its bare name: `comptime_error("…")`.
///
/// # Panics
///
/// - Always panics with `baml.panics.UserPanic`.
function error(message: string) -> never throws never {
    root.sys.panic(root.comptime._error_mark() + message)
}

/// (internal) What a panic of `error` starts with.
// NOTE: a function, since the `baml` package cannot have globals: its own
// initialization would need packages that need `baml`.
function _error_mark() -> string throws never {
    "@@comptime-error@@"
}

/// (internal) What a function whose own `comptime` code has not run yet panics
/// with. The compiler runs what called it again, after that code. A program sees it
/// only if something that is not BAML code calls the function.
function _pending_mark() -> string throws never {
    "a function with `comptime` code can only run with types that are known when the program is compiled"
}

/// (internal) The body of a function that only its copies are compiled for.
function _pending() -> never throws never {
    root.sys.panic(root.comptime._pending_mark())
}

/// (internal) A piece of the code that is left of a function.
class _Piece {
    /// The piece of the source with this number, or `-1` for `code`.
    same: int,
    code: string,
    /// Whether the names of types in `code` are those of a running program, which
    /// does not know in which package they are used.
    is_value: bool,
    /// The number of the place that `code` stands for.
    at: int,
}

/// (internal) An error and the number of its place.
class _Failure {
    at: int,
    message: string,
}

/// (internal) What one piece of `comptime` code made.
class _Output {
    pieces: _Piece[],
    failures: _Failure[],
    /// Whether it needs code that has not run yet.
    pending: bool,
    /// The number of the place that is being run.
    at: int,

    function new() -> _Output throws never {
        _Output {
            pieces: [],
            failures: [],
            pending: false,
            at: 0,
        }
    }

    function same(self, number: int) -> void throws never {
        self.pieces.push(_Piece {
            same: number,
            code: "",
            is_value: false,
            at: 0,
        });
    }

    function code(self, at: int, code: string) -> void throws never {
        self.pieces.push(_Piece {
            same: -1,
            code: code,
            is_value: false,
            at: at,
        });
    }

    function value_code(self, at: int, code: string) -> void throws never {
        self.pieces.push(_Piece {
            same: -1,
            code: code,
            is_value: true,
            at: at,
        });
    }

    /// The code of a value of type `type`: an empty list does not say what it is
    /// a list of.
    function value<V>(self, at: int, type: string, value: V) -> void throws never {
        let code = root.comptime._code(value);
        let is_simple = match (value) {
            string | int | float | bool | null | bigint | reflect.Type => true,
            _ => type == "",
        };
        let (let before, let after) = if (code.starts_with("-")) {
            ("(", ")")
        } else if (is_simple) {
            ("", "")
        } else {
            (`({ let value: ${type} = `, "; value })")
        };
        self.code(at, before);
        self.value_code(at, code);
        self.code(at, after);
    }

    /// The name of a field, with `after`.
    function name(self, at: int, field: reflect.class.Field, after: string) -> void throws never {
        self.code(at, field.name + after);
    }

    function fail(self, at: int, message: string) -> void throws never {
        self.failures.push(_Failure {
            at: at,
            message: message,
        });
    }

    /// Records why the code at `self.at` stopped.
    function stopped(self, error: unknown) -> void throws never {
        let message = match (error) {
            let panic: root.panics.UserPanic => panic.message,
            let error: reflect.errors.InvalidArgument => error.message,
            _ => `${error}`,
        };
        if (message.includes(root.comptime._pending_mark())) {
            self.pending = true;
            return;
        }
        let mark = root.comptime._error_mark();
        self.fail(self.at, if (message.starts_with(mark)) {
            message.replace_all(mark, "")
        } else {
            `this code failed while compiling: ${message}`
        });
    }
}

/// (internal) The code that makes `value` again.
function _code(value: unknown) -> string throws never {
    match (value) {
        let text: string => root.ast._string_literal(text),
        let number: int => number.to_string(),
        let number: bigint => `${number}n`,
        let number: float => number.to_string(),
        let value: bool => value.to_string(),
        null => "null",
        let type: reflect.Type => `reflect.Type.of<${type}>()`,
        _ => root.comptime._parts_code(value),
    }
}

/// (internal) The code of a value that is made of others.
function _parts_code(value: unknown) -> string throws never {
    let type = reflect.Type.of_value(value);
    match (type.kind()) {
        let list_type: reflect.Array => {
            // A list of `string` is no `unknown[]`.
            let type Element = list_type.element_type();
            let list: Element[] = value else {
                root.comptime.error(`a value of type \`${type}\` cannot be read`);
            };
            let items = list.map((item) -> { root.comptime._code(item) });
            `[${items.join(", ")}]`
        },
        let map_type: reflect.Map => {
            let type Key = map_type.key_type();
            let type Value = map_type.value_type();
            let entries: map<Key, Value> = value else {
                root.comptime.error(`a value of type \`${type}\` cannot be read`);
            };
            let items: string[] = [];
            for (let key in entries.keys()) {
                items.push(
                    `${root.comptime._code(key)}: ${root.comptime._code(entries[key])}`,
                );
            }
            `map { ${items.join(", ")} }`
        },
        _ => root.comptime._object_code(value),
    }
}

/// (internal) The code of an enum value or an object.
function _object_code(value: unknown) -> string throws never {
    let type = reflect.Type.of_value(value);
    if (type.as_enum() != null) {
        let name = reflect.Enum.get_value(value) catch_all (e) {
            _ => root.comptime.error("an enum value has no name"),
        };
        return `${type}.${name}`;
    }
    let class_type: reflect.Class = type.as_class() else {
        root.comptime.error(
            `a value of type \`${type}\` cannot be used when the program runs`,
        );
    };
    let fields: string[] = [];
    for (let field in class_type.fields()) {
        if (field.name.starts_with("_")) {
            root.comptime.error(
                `a \`${type}\` cannot be used when the program runs: its field \`${field.name}\` is internal`,
            );
        }
        let inner = reflect.Class.get_field<unknown>(value, field.name) catch_all (e) {
            _ => root.comptime.error(`the field \`${field.name}\` of a \`${type}\` has no value`),
        };
        fields.push(`${field.name}: ${root.comptime._code(inner)}`);
    }
    `${type} { ${fields.join(", ")} }`
}

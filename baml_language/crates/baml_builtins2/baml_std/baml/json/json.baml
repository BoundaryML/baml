type json = null | bool | int | bigint | float | string | json[] | map<string, json>;

enum Naming {
    Declared,
    Aliased,
}

function _aliased(naming: Naming) -> bool {
    match (naming) {
        Naming.Aliased => true,
        Naming.Declared => false,
    }
}

class ParseError {
    message: string,
}

class DecodeError {
    message: string,
    path: string,
}

class SerializationError {
    message: string,
    path: string,
    reason: string,
}

//rust:allow_object_writes
rust "std_json" function parse(s: string) -> json throws ParseError

function decode<T>(s: string, naming: Naming = Naming.Declared) -> T
    throws ParseError | DecodeError
{
    _decode<T>(s, _aliased(naming))
}

//baml:dispatches from_json
//baml:trust_me_bro
function _decode<T>(s: string, aliased: bool) -> T throws ParseError | DecodeError {
    `
        let _3: type;
        bb0: {
            _3 = load_type(T);
            _0 = do_not_use_heap_call json_decode<copy _3>(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

function stringify(
    value: unknown,
    naming: Naming = Naming.Declared,
    indent: int | string = 0,
    omit_nulls: bool = false,
) -> string throws SerializationError {
    _stringify(value, _aliased(naming), indent, omit_nulls)
}

//baml:dispatches to_json
//baml:trust_me_bro
function _stringify(value: unknown, aliased: bool, indent: int | string, omit_nulls: bool) -> string
    throws SerializationError
{
    `
        bb0: {
            _0 = do_not_use_heap_call json_stringify(copy _1, copy _2, copy _3, copy _4) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

function from(value: unknown, naming: Naming = Naming.Declared, omit_nulls: bool = false) -> json
    throws SerializationError
{
    _from(value, _aliased(naming), omit_nulls)
}

//baml:dispatches to_json
//baml:trust_me_bro
function _from(value: unknown, aliased: bool, omit_nulls: bool) -> json throws SerializationError {
    `
        bb0: {
            _0 = do_not_use_heap_call json_from(copy _1, copy _2, copy _3) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

function to<T>(j: json, naming: Naming = Naming.Declared) -> T throws DecodeError {
    _to<T>(j, _aliased(naming))
}

//baml:dispatches from_json
//baml:trust_me_bro
function _to<T>(j: json, aliased: bool) -> T throws DecodeError {
    `
        let _3: type;
        bb0: {
            _3 = load_type(T);
            _0 = do_not_use_heap_call json_to<copy _3>(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

function field(j: json, key: string) -> json throws never {
    match (j) {
        let obj: map<string, json> => obj.get(key),
        _ => null,
    }
}

class PathError {
    message: string,
    selector: string,
}

function _path(j: json, selector: string) -> json throws PathError {
    if (!selector.starts_with(".") && !selector.starts_with("[")) {
        throw PathError {
            message: `selector must start with '.' or '[' (jq style), got '${selector}'`,
            selector: selector,
        };
    }
    let chars = selector.chars();
    let n = chars.length();
    let current = j;
    let i = 0;
    while (i < n) {
        if (chars[i] == ".") {
            i += 1;
            let start = i;
            while (i < n && chars[i] != "." && chars[i] != "[") {
                i += 1;
            }
            if (i > start) {
                let key = selector.slice(start, i);
                current = match (current) {
                    let obj: map<string, json> => {
                        if (!obj.has(key)) {
                            throw PathError {
                                message: `missing field '${key}'`,
                                selector: selector,
                            };
                        }
                        obj.get(key)
                    },
                    _ => {
                        throw PathError {
                            message: `field access '.${key}' on a non-object`,
                            selector: selector,
                        };
                    },
                };
            }
            continue;
        }
        if (chars[i] != "[") {
            throw PathError {
                message: `expected '.' or '[' at offset ${i}`,
                selector: selector,
            };
        }
        i += 1;
        if (i >= n) {
            throw PathError {
                message: "unterminated '[' segment",
                selector: selector,
            };
        }
        let first = chars[i];
        if (first == "\"" || first == "'") {
            i += 1;
            let key_parts: string[] = [];
            let closed = false;
            while (i < n) {
                let ch = chars[i];
                if (ch == "\\") {
                    if (i + 1 >= n) {
                        throw PathError {
                            message: "unterminated escape in quoted bracket key",
                            selector: selector,
                        };
                    }
                    key_parts.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if (ch == first) {
                    closed = true;
                    break;
                }
                key_parts.push(ch);
            }
            if (!closed || i >= n || chars[i] != "]") {
                throw PathError {
                    message: "unterminated quoted bracket key",
                    selector: selector,
                };
            }
            i += 1;
            let key = key_parts.join("");
            current = match (current) {
                let obj: map<string, json> => {
                    if (!obj.has(key)) {
                        throw PathError {
                            message: `missing field '${key}'`,
                            selector: selector,
                        };
                    }
                    obj.get(key)
                },
                _ => {
                    throw PathError {
                        message: `field access '.${key}' on a non-object`,
                        selector: selector,
                    };
                },
            };
            continue;
        }
        let start = i;
        while (i < n && chars[i] != "]") {
            i += 1;
        }
        if (i >= n) {
            throw PathError {
                message: "unterminated '[' segment",
                selector: selector,
            };
        }
        let token = selector.slice(start, i);
        i += 1;
        let index = int.parse(token) catch (_) {
            root.errors.ParseError => {
                throw PathError {
                    message: `bad bracket token '[${token}]'`,
                    selector: selector,
                };
            },
        };
        current = match (current) {
            let arr: json[] => {
                let len = arr.length();
                if (index < 0 || index >= len) {
                    throw PathError {
                        message: `index [${index}] out of bounds (length ${len})`,
                        selector: selector,
                    };
                }
                arr[index]
            },
            _ => {
                throw PathError {
                    message: `index [${index}] on a non-array`,
                    selector: selector,
                };
            },
        };
    }
    current
}

function path<T>(j: json, selector: string) -> T throws PathError {
    let leaf = _path(j, selector);
    to<T>(leaf) catch (_) {
        DecodeError => {
            throw PathError {
                message: "leaf does not coerce to the requested type",
                selector: selector,
            };
        },
    }
}

function path_or<T>(j: json, selector: string, default: T) -> T throws never {
    path<T>(j, selector) catch (_) {
        PathError => default,
    }
}

function schema(t: reflect.Type, naming: Naming = Naming.Declared) -> json
    throws root.errors.Unsupported
{
    _schema(t, _aliased(naming))
}

//baml:effects none
//rust:async
rust "std_json" function _schema(t: reflect.Type, aliased: bool) -> json
    throws root.errors.Unsupported

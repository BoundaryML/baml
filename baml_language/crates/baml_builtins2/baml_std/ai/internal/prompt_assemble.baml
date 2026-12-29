// Pure-BAML structural prompt assembly (`ai.internal.assemble_prompt`) and
// message helpers backing `ai.Prompt`. Nothing here except `assemble_prompt`
// is part of the `ai.internal` non-underscore surface.

/// Assemble a structural `ai.Prompt` from a tagged template's flattened
/// `parts` and `values`. `ai.Role` values start new messages; media and
/// `ai.CacheDelimiter` values remain structural until a provider lowers the
/// prompt.
function assemble_prompt(parts: string[], values: unknown[]) -> root.Prompt throws never {
    let pending: _PendingMessage[] = [];
    let current_role: _PendingRole? = null;
    let content: root.PromptPart[] = [];

    let parts_len = parts.length();
    let values_len = values.length();
    let index = 0;
    while (index < values_len) {
        if (index < parts_len) {
            _push_text(mut content, parts[index]);
        }

        let value = values[index].clone();
        if let role: root.Role = value {
            let validated = _validate_and_clone_role_metadata(role.name, role.metadata);
            let next_role = _PendingRole {
                name: role.name,
                metadata: validated.0,
                synthetic: validated.1,
            };
            if let prev_role: _PendingRole = current_role {
                pending.push(_PendingMessage {
                    role: prev_role.clone(),
                    parts: content,
                });
                content = [];
            }
            current_role = next_role;
        } else {
            let active: unknown[] = [];
            _render_value_to_parts(value, false, mut content, mut active, 0);
        }

        index += 1;
    }

    if (values_len < parts_len) {
        _push_text(mut content, parts[values_len]);
    }

    let out_messages: root.PromptMessage[] = [];
    if let last_role: _PendingRole = current_role {
        pending.push(_PendingMessage {
            role: last_role.clone(),
            parts: content,
        });
        // Legacy renderer parity: when the prompt carries ANY authored role
        // marker, every message's content is edge-trimmed — including a
        // leading synthetic system chunk. A prompt with only the assembler's
        // synthetic system role keeps its rendered bytes untouched.
        let trim = false;
        for (let pm in pending) {
            if (!pm.role.synthetic) {
                trim = true;
                break;
            }
        }
        for (let pm in pending) {
            let final_parts = _finalize_parts(pm.parts, trim);
            out_messages.push(root.PromptMessage {
                role: pm.role.name,
                content: _parts_to_text(final_parts),
                parts: final_parts,
                metadata: pm.role.metadata,
            });
        }
    } else {
        let final_parts = _finalize_parts(content, false);
        out_messages.push(root.PromptMessage {
            role: "",
            content: _parts_to_text(final_parts),
            parts: final_parts,
            metadata: {},
        });
    }

    root.Prompt {
        _messages: out_messages,
    }
}

class _PendingRole {
    name: string,
    metadata: map<string, baml.json.json>,
    synthetic: bool,
}

class _PendingMessage {
    role: _PendingRole,
    parts: root.PromptPart[],
}

/// (internal) Copy an optional `uint8array` so stored/returned media parts do
/// not share a mutable backing buffer with callers.
function _clone_opt_bytes(bytes: uint8array?) -> uint8array? throws never {
    if let b: uint8array = bytes {
        b.slice(0, b.length())
    } else {
        null
    }
}

/// (internal) Clone a concrete `MediaPart` and its optional byte buffer.
function _clone_media_part(media: root.MediaPart) -> root.MediaPart throws never {
    match (media) {
        let m: baml.media.Image => baml.media.Image {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        let m: baml.media.Audio => baml.media.Audio {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        let m: baml.media.Video => baml.media.Video {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        let m: baml.media.Pdf => baml.media.Pdf {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
    }
}

/// (internal) Deep-clone one `PromptMessage` so callers mutating the returned
/// list, parts, media, or metadata cannot mutate the `ai.Prompt` it came from.
function _clone_prompt_message(msg: root.PromptMessage) -> root.PromptMessage throws never {
    let parts: root.PromptPart[] = [];
    for (let part in msg.parts) {
        if let delim: root.CacheDelimiter = part {
            parts.push(root.CacheDelimiter {
                args: _clone_json(delim.args),
            });
        } else if let media: root.MediaPart = part {
            parts.push(_clone_media_part(media));
        } else {
            parts.push(part);
        }
    }
    let metadata: map<string, baml.json.json> = {};
    for (let (let k, let v) in msg.metadata.entries()) {
        let _ = metadata.set(k, _clone_json(v));
    }
    root.PromptMessage {
        role: msg.role,
        content: msg.content,
        parts: parts,
        metadata: metadata,
    }
}

/// (internal) Deep-clone a validated `baml.json.json` value.
function _clone_json(value: baml.json.json) -> baml.json.json throws never {
    match (value) {
        let obj: map<string, baml.json.json> => {
            let out: map<string, baml.json.json> = {};
            for (let (let k, let v) in obj.entries()) {
                let _ = out.set(k, _clone_json(v));
            }
            out
        },
        let arr: baml.json.json[] => {
            let out: baml.json.json[] = [];
            for (let item in arr) {
                out.push(_clone_json(item));
            }
            out
        },
        _ => value,
    }
}

/// (internal) Validate a `json` value carried by a prompt (`Role.metadata` or
/// `CacheDelimiter.args`) by round-tripping through JSON text. Non-finite
/// floats and cyclic structures panic with `baml.panics.UserPanic`.
function _validate_and_clone_json(value: baml.json.json, what: string) -> baml.json.json
    throws never
{
    let encoded = baml.json.stringify(value) catch (_) {
        baml.json.SerializationError { message, path } => {
            let detail = if (path == "") {
                message
            } else {
                message + ", at `" + path + "`"
            };
            baml.sys.panic(what + ": " + detail)
        },
    };
    baml.json.parse(encoded) catch (_) {
        baml.json.ParseError { message } => { baml.sys.panic(what + ": " + message) },
    }
}

/// (internal) Validate and clone a role's metadata map, stripping the reserved
/// `__baml_synthetic_role` flag without mutating the caller's map.
function _validate_and_clone_role_metadata(
    role_name: string,
    metadata: map<string, baml.json.json>,
) -> (map<string, baml.json.json>, bool) throws never {
    if (metadata.length() == 0) {
        return ({}, false);
    }
    let what = "the `metadata` of role `" + role_name + "`";
    let cloned = _validate_and_clone_json(metadata, what);
    let out: map<string, baml.json.json> = {};
    let synthetic = false;
    if let obj: map<string, baml.json.json> = cloned {
        for (let (let k, let v) in obj.entries()) {
            if (k == "__baml_synthetic_role") {
                synthetic = true;
            } else {
                let _ = out.set(k, move v);
            }
        }
    }
    (out, synthetic)
}

/// (internal) Validate and clone a `CacheDelimiter`'s `args`.
function _validate_and_clone_cache_args(args: baml.json.json) -> baml.json.json throws never {
    if (args == null) {
        return null;
    }
    _validate_and_clone_json(args, "the `args` of an `ai.CacheDelimiter`")
}

/// (internal) Append non-empty text, coalescing with a trailing string part.
function _push_text(mut parts: root.PromptPart[], text: string) -> void throws never {
    if (text == "") {
        return;
    }
    let n = parts.length();
    if (n > 0) {
        if let prev: string = parts[n - 1] {
            parts[n - 1] = prev + text;
            return;
        }
    }
    parts.push(text);
}

/// (internal) Trim leading whitespace off a run of parts: whitespace-only text
/// parts are dropped and the first non-empty text part is start-trimmed.
/// `CacheDelimiter` is transparent; `MediaPart` stops the trim.
function _trim_leading_text(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    let out: root.PromptPart[] = [];
    let done = false;
    for (let part in parts) {
        if (done) {
            out.push(move part);
            continue;
        }
        if let text: string = part {
            let trimmed = text.trim_start();
            if (trimmed != "") {
                out.push(trimmed);
                done = true;
            }
        } else if let delim: root.CacheDelimiter = part {
            out.push(delim.clone());
        } else {
            out.push(part);
            done = true;
        }
    }
    out
}

/// (internal) Trailing counterpart of `_trim_leading_text`.
function _trim_trailing_text(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    let rev: root.PromptPart[] = [];
    let done = false;
    let i = parts.length() - 1;
    while (i >= 0) {
        let part = parts[i].clone();
        i -= 1;
        if (done) {
            rev.push(move part);
            continue;
        }
        if let text: string = part {
            let trimmed = text.trim_end();
            if (trimmed != "") {
                rev.push(trimmed);
                done = true;
            }
        } else if let delim: root.CacheDelimiter = part {
            rev.push(delim.clone());
        } else {
            rev.push(part);
            done = true;
        }
    }
    let out: root.PromptPart[] = [];
    let j = rev.length() - 1;
    while (j >= 0) {
        out.push(rev[j].clone());
        j -= 1;
    }
    out
}

/// (internal) Merge adjacent string parts in order.
function _merge_adjacent_parts(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    let out: root.PromptPart[] = [];
    for (let part in parts) {
        if let text: string = part {
            _push_text(mut out, text);
        } else {
            out.push(move part);
        }
    }
    out
}

/// (internal) Apply edge trimming (when `trim` holds), media-boundary trimming
/// (when any `MediaPart` is present), adjacent-string merging, and the empty
/// message `[""]` sentinel.
function _finalize_parts(raw: root.PromptPart[], trim: bool) -> root.PromptPart[] throws never {
    let parts = if (trim) {
        _trim_trailing_text(_trim_leading_text(raw))
    } else {
        raw.clone()
    };

    let has_media = false;
    for (let part in parts) {
        if (part is root.MediaPart) {
            has_media = true;
            break;
        }
    }

    if (has_media) {
        let trimmed: root.PromptPart[] = [];
        let run: root.PromptPart[] = [];
        for (let part in parts) {
            if (part is root.MediaPart) {
                let cleaned = _trim_trailing_text(_trim_leading_text(run));
                for (let item in cleaned) {
                    trimmed.push(move item);
                }
                run = [];
                trimmed.push(part);
            } else {
                run.push(move part);
            }
        }
        let tail = _trim_trailing_text(_trim_leading_text(run));
        for (let item in tail) {
            trimmed.push(move item);
        }
        parts = trimmed;
    }

    let merged = _merge_adjacent_parts(parts);
    if (merged.length() == 0) {
        return [""];
    }
    merged
}

/// (internal) Readable text projection of a finalized part list.
function _parts_to_text(parts: root.PromptPart[]) -> string throws never {
    let chunks: string[] = [];
    for (let part in parts) {
        if let text: string = part {
            chunks.push(text);
        } else if let media: root.MediaPart = part {
            chunks.push(_format_media_part(media));
        }
    }
    chunks.join("")
}

/// (internal) Format a `MediaPart` to match `bex_vm_types::MediaValue`'s
/// `Display` placeholder (`<kind>::url(..., loaded=false)` or
/// `<kind>::base64(..., len=N)`).
function _format_media_part(media: root.MediaPart) -> string throws never {
    let kind = match (media) {
        let _img: baml.media.Image => "image",
        let _aud: baml.media.Audio => "audio",
        let _vid: baml.media.Video => "video",
        let _pdf: baml.media.Pdf => "pdf",
    };
    let url: string? = match (media) {
        let m: baml.media.Image => m._url,
        let m: baml.media.Audio => m._url,
        let m: baml.media.Video => m._url,
        let m: baml.media.Pdf => m._url,
    };
    if let u: string = url {
        return kind + "::url(" + u + ", loaded=false)";
    }
    let held_b64: string? = match (media) {
        let m: baml.media.Image => m._base64,
        let m: baml.media.Audio => m._base64,
        let m: baml.media.Video => m._base64,
        let m: baml.media.Pdf => m._base64,
    };
    let held_bytes: uint8array? = match (media) {
        let m: baml.media.Image => m._bytes,
        let m: baml.media.Audio => m._bytes,
        let m: baml.media.Video => m._bytes,
        let m: baml.media.Pdf => m._bytes,
    };
    let b64 = if let text: string = held_b64 {
        text
    } else if let bytes: uint8array = held_bytes {
        bytes.to_base64()
    } else {
        ""
    };
    let byte_len = b64.byte_length();
    if (byte_len <= 10) {
        kind + "::base64(" + b64 + ", len=" + string.from(byte_len) + ")"
    } else {
        let char_len = b64.length();
        let start = b64.slice(0, 5);
        let end = b64.slice(char_len - 5, char_len);
        kind + "::base64(" + start + "..." + end + ", len=" + string.from(byte_len) + ")"
    }
}

/// (internal) Convert a user-defined `baml.media.Media` class instance to its
/// concrete `MediaPart` wrapper when its `_mime_type` names a concrete kind.
function _extract_user_media_part(value: unknown) -> root.MediaPart? throws never {
    if let media: baml.media.Media = value {
        if let raw_mime: string = media._mime_type {
            let mime = raw_mime.trim().to_lower_case();
            if (mime == "application/pdf") {
                return baml.media.Pdf {
                    _url: media._url,
                    _bytes: _clone_opt_bytes(media._bytes),
                    _base64: media._base64,
                    _mime_type: media._mime_type,
                    _name: media._name,
                };
            }
            if (mime.starts_with("image/")) {
                return baml.media.Image {
                    _url: media._url,
                    _bytes: _clone_opt_bytes(media._bytes),
                    _base64: media._base64,
                    _mime_type: media._mime_type,
                    _name: media._name,
                };
            }
            if (mime.starts_with("audio/")) {
                return baml.media.Audio {
                    _url: media._url,
                    _bytes: _clone_opt_bytes(media._bytes),
                    _base64: media._base64,
                    _mime_type: media._mime_type,
                    _name: media._name,
                };
            }
            if (mime.starts_with("video/")) {
                return baml.media.Video {
                    _url: media._url,
                    _bytes: _clone_opt_bytes(media._bytes),
                    _base64: media._base64,
                    _mime_type: media._mime_type,
                    _name: media._name,
                };
            }
        }
    }
    null
}

/// (internal) Whether `value` is already on the current recursion stack.
function _in_active(active: unknown[], value: unknown) -> bool throws never {
    for (let item in active) {
        if (item == value) {
            return true;
        }
    }
    false
}

/// (internal) Format a string as nested inside a container (`"..."` escaped).
function _quote_nested_string(text: string) -> string throws never {
    let wrapped = string.from([text]);
    if (wrapped != "[<...>]" && wrapped.length() >= 2) {
        return wrapped.slice(1, wrapped.length() - 1);
    }
    baml.json.stringify(text) catch (_) {
        baml.json.SerializationError => "\"" + text + "\"",
    }
}

/// (internal) Format any value as nested inside a container.
function _nested_string(value: unknown) -> string throws never {
    if let text: string = value {
        return _quote_nested_string(text);
    }
    string.from(value)
}

/// (internal) Strip namespace prefix and generic arguments from a class name.
function _short_class_name(qualified: string) -> string throws never {
    let base = if let lt: int = qualified.index_of("<") {
        qualified.slice(0, lt)
    } else {
        qualified
    };
    if let dot: int = base.last_index_of(".") {
        base.slice(dot + 1, base.length())
    } else {
        base
    }
}

/// (internal) Check whether `actual` (from `string.from(instance)`) matches
/// the default structural class formatting for `short_name` and its fields.
/// A mismatch indicates an explicit `baml.ToString` override, which owns its
/// whole subtree.
function _matches_structural_class_string(
    actual: string,
    short_name: string,
    fields: reflect.class.Field[],
    field_vals: unknown[],
) -> bool throws never {
    let n = fields.length();
    if (n == 0) {
        return actual == short_name;
    }
    let prefix = short_name + " { ";
    if (!actual.starts_with(prefix) || !actual.ends_with(" }")) {
        return false;
    }
    let chunks: string[] = [prefix];
    let i = 0;
    while (i < n) {
        if (i > 0) {
            chunks.push(", ");
        }
        chunks.push(fields[i].name);
        chunks.push(": ");
        chunks.push(_nested_string(field_vals[i]));
        i += 1;
    }
    chunks.push(" }");
    actual == chunks.join("")
}

/// (internal) Whether `value` or any reachable child holds a structural prompt
/// part (`MediaPart`, concrete user `Media`, or `CacheDelimiter`).
function _contains_special(value: unknown, mut active: unknown[], depth: int) -> bool throws never {
    if (
        value == null
            || value is bool
            || value is int
            || value is float
            || value is bigint
            || value is string
            || value is uint8array
    ) {
        return false;
    }
    if (value is root.MediaPart || value is root.CacheDelimiter) {
        return true;
    }
    if (_extract_user_media_part(value) != null) {
        return true;
    }
    if (_in_active(active, value)) {
        return false;
    }

    let ty = reflect.Type.of_value(value);
    if let arr_ty: reflect.Array = ty.as_array() {
        active.push(value.clone());
        let found = _contains_special_array(arr_ty, value, mut active, depth);
        let _ = active.pop();
        return found;
    }
    if let map_ty: reflect.Map = ty.as_map() {
        active.push(value.clone());
        let found = _contains_special_map(map_ty, value, mut active, depth);
        let _ = active.pop();
        return found;
    }
    if let tuple_ty: reflect.Tuple = ty.as_tuple() {
        active.push(value.clone());
        let found = _contains_special_tuple(tuple_ty, value, mut active, depth);
        let _ = active.pop();
        return found;
    }
    if let cls: reflect.AnyClass = value {
        active.push(value.clone());
        let found = _contains_special_class(cls, mut active, depth);
        let _ = active.pop();
        return found;
    }
    false
}

function _contains_special_array(
    arr_ty: reflect.Array,
    value: unknown,
    mut active: unknown[],
    depth: int,
) -> bool throws never {
    let type E = arr_ty.element_type();
    if let arr: E[] = value {
        let n = arr.length();
        let i = 0;
        while (i < n) {
            let elem: unknown = arr[i].clone();
            if (_contains_special(elem, mut active, depth + 1)) {
                return true;
            }
            i += 1;
        }
    }
    false
}

function _contains_special_map_typed<K, V>(value: unknown, mut active: unknown[], depth: int) -> bool
    throws never
{
    if let m: map<K, V> = value {
        let n = m.length();
        let i = 0;
        while (i < n) {
            if let pair: (K, V) = m._entry_at(i) {
                let k: unknown = pair.0;
                let v: unknown = pair.1;
                if (
                    _contains_special(k, mut active, depth + 1)
                        || _contains_special(v, mut active, depth + 1)
                ) {
                    return true;
                }
            }
            i += 1;
        }
    }
    false
}

function _contains_special_map(
    map_ty: reflect.Map,
    value: unknown,
    mut active: unknown[],
    depth: int,
) -> bool throws never {
    let type K = map_ty.key_type();
    let type V = map_ty.value_type();
    _contains_special_map_typed<K, V>(value, mut active, depth)
}

function _contains_special_tuple(
    tuple_ty: reflect.Tuple,
    value: unknown,
    mut active: unknown[],
    depth: int,
) -> bool throws never {
    let n = tuple_ty.element_types().length();
    let i = 0;
    while (i < n) {
        let elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        if (_contains_special(elem, mut active, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

function _contains_special_class(cls: reflect.AnyClass, mut active: unknown[], depth: int) -> bool
    throws never
{
    let fields = cls.list_fields();
    let n = fields.length();
    let i = 0;
    while (i < n) {
        let field_val: unknown = fields[i].value<unknown>() catch (_) {
            reflect.errors.TypeMismatch => null,
        };
        if (_contains_special(field_val, mut active, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

/// (internal) Render an interpolated value into `parts`, preserving media and
/// `CacheDelimiter` nodes structurally while honoring `baml.ToString`
/// overrides at every depth.
function _render_value_to_parts(
    value: unknown,
    nested: bool,
    mut parts: root.PromptPart[],
    mut active: unknown[],
    depth: int,
) -> void throws never {
    if let text: string = value {
        if (nested) {
            _push_text(mut parts, _quote_nested_string(text));
        } else {
            _push_text(mut parts, text);
        }
        return;
    }
    if (
        value == null
            || value is bool
            || value is int
            || value is float
            || value is bigint
            || value is uint8array
    ) {
        _push_text(mut parts, string.from(value));
        return;
    }
    if let media: root.MediaPart = value {
        parts.push(_clone_media_part(media));
        return;
    }
    if let delim: root.CacheDelimiter = value {
        parts.push(root.CacheDelimiter {
            args: _validate_and_clone_cache_args(delim.args),
        });
        return;
    }

    if (!_contains_special(value, mut active, depth)) {
        _push_text(mut parts, string.from(value));
        return;
    }

    if (_in_active(active, value)) {
        _push_text(mut parts, "…");
        return;
    }

    let ty = reflect.Type.of_value(value);
    if let arr_ty: reflect.Array = ty.as_array() {
        active.push(value.clone());
        _render_array_to_parts(arr_ty, value, mut parts, mut active, depth);
        let _ = active.pop();
        return;
    }
    if let map_ty: reflect.Map = ty.as_map() {
        active.push(value.clone());
        _render_map_to_parts(map_ty, value, mut parts, mut active, depth);
        let _ = active.pop();
        return;
    }
    if let tuple_ty: reflect.Tuple = ty.as_tuple() {
        active.push(value.clone());
        _render_tuple_to_parts(tuple_ty, value, mut parts, mut active, depth);
        let _ = active.pop();
        return;
    }
    if let class_ty: reflect.Class = ty.as_class() {
        if let cls: reflect.AnyClass = value {
            let short_name = _short_class_name(class_ty.name());
            let fields = cls.list_fields();
            let field_vals: unknown[] = [];
            let n = fields.length();
            let i = 0;
            while (i < n) {
                let fv: unknown = fields[i].value<unknown>() catch (_) {
                    reflect.errors.TypeMismatch => null,
                };
                field_vals.push(move fv);
                i += 1;
            }

            if (ty.implements(reflect.Type.of<baml.ToString>())) {
                let actual = string.from(value);
                if (!_matches_structural_class_string(actual, short_name, fields, field_vals)) {
                    _push_text(mut parts, actual);
                    return;
                }
            }

            if let media: root.MediaPart = _extract_user_media_part(value) {
                parts.push(media);
                return;
            }

            active.push(value.clone());
            if (n == 0) {
                _push_text(mut parts, short_name);
            } else {
                _push_text(mut parts, short_name + " { ");
                let j = 0;
                while (j < n) {
                    if (j > 0) {
                        _push_text(mut parts, ", ");
                    }
                    _push_text(mut parts, fields[j].name + ": ");
                    _render_value_to_parts(field_vals[j], true, mut parts, mut active, depth + 1);
                    j += 1;
                }
                _push_text(mut parts, " }");
            }
            let _ = active.pop();
            return;
        }
    }

    _push_text(mut parts, string.from(value));
}

function _render_array_to_parts(
    arr_ty: reflect.Array,
    value: unknown,
    mut parts: root.PromptPart[],
    mut active: unknown[],
    depth: int,
) -> void throws never {
    let type E = arr_ty.element_type();
    if let arr: E[] = value {
        _push_text(mut parts, "[");
        let n = arr.length();
        let i = 0;
        while (i < n) {
            if (i > 0) {
                _push_text(mut parts, ", ");
            }
            let elem: unknown = arr[i].clone();
            _render_value_to_parts(elem, true, mut parts, mut active, depth + 1);
            i += 1;
        }
        _push_text(mut parts, "]");
    } else {
        _push_text(mut parts, string.from(value));
    }
}

function _render_map_to_parts_typed<K, V>(
    value: unknown,
    mut parts: root.PromptPart[],
    mut active: unknown[],
    depth: int,
) -> void throws never {
    if let m: map<K, V> = value {
        _push_text(mut parts, "{");
        let n = m.length();
        let i = 0;
        while (i < n) {
            if let pair: (K, V) = m._entry_at(i) {
                if (i > 0) {
                    _push_text(mut parts, ", ");
                }
                let k: unknown = pair.0;
                let v: unknown = pair.1;
                _render_value_to_parts(k, true, mut parts, mut active, depth + 1);
                _push_text(mut parts, ": ");
                _render_value_to_parts(v, true, mut parts, mut active, depth + 1);
            }
            i += 1;
        }
        _push_text(mut parts, "}");
    } else {
        _push_text(mut parts, string.from(value));
    }
}

function _render_map_to_parts(
    map_ty: reflect.Map,
    value: unknown,
    mut parts: root.PromptPart[],
    mut active: unknown[],
    depth: int,
) -> void throws never {
    let type K = map_ty.key_type();
    let type V = map_ty.value_type();
    _render_map_to_parts_typed<K, V>(value, mut parts, mut active, depth)
}

function _render_tuple_to_parts(
    tuple_ty: reflect.Tuple,
    value: unknown,
    mut parts: root.PromptPart[],
    mut active: unknown[],
    depth: int,
) -> void throws never {
    let n = tuple_ty.element_types().length();
    _push_text(mut parts, "(");
    let i = 0;
    while (i < n) {
        if (i > 0) {
            _push_text(mut parts, ", ");
        }
        let elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        _render_value_to_parts(elem, true, mut parts, mut active, depth + 1);
        i += 1;
    }
    if (n == 1) {
        _push_text(mut parts, ",");
    }
    _push_text(mut parts, ")");
}

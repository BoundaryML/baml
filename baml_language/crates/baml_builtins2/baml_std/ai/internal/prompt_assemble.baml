function assemble_prompt(parts: string[], values: unknown[]) -> root.Prompt throws never {
    own pending: _PendingMessage[] = [];
    own current_role: _PendingRole? = null;
    own content: root.PromptPart[] = [];

    own parts_len = parts.length();
    own values_len = values.length();
    own index = 0;
    while (index < values_len) {
        if (index < parts_len) {
            _push_text(content, parts[index]);
        }

        own value = values[index];
        if own role: root.Role = value {
            own validated = _validate_and_clone_role_metadata(role.name, role.metadata);
            own next_role = _PendingRole {
                name: role.name,
                metadata: validated.0,
                synthetic: validated.1,
            };
            if own prev_role: _PendingRole = current_role {
                pending.push(_PendingMessage {
                    role: prev_role,
                    parts: content,
                });
                content = [];
            }
            current_role = next_role;
        } else {
            own active: unknown[] = [];
            _render_value_to_parts(value, false, content, active, 0);
        }

        index += 1;
    }

    if (values_len < parts_len) {
        _push_text(content, parts[values_len]);
    }

    own out_messages: root.PromptMessage[] = [];
    if own last_role: _PendingRole = current_role {
        pending.push(_PendingMessage {
            role: last_role,
            parts: content,
        });
        // Legacy renderer parity: when the prompt carries ANY authored role
        // marker, every message's content is edge-trimmed — including a
        // leading synthetic system chunk. A prompt with only the assembler's
        // synthetic system role keeps its rendered bytes untouched.
        own trim = false;
        for (own pm in pending) {
            if (!pm.role.synthetic) {
                trim = true;
                break;
            }
        }
        for (own pm in pending) {
            own final_parts = _finalize_parts(pm.parts, trim);
            out_messages.push(root.PromptMessage {
                role: pm.role.name,
                content: _parts_to_text(final_parts),
                parts: final_parts,
                metadata: pm.role.metadata,
            });
        }
    } else {
        own final_parts = _finalize_parts(content, false);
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

function _clone_opt_bytes(bytes: uint8array?) -> uint8array? throws never {
    if own b: uint8array = bytes {
        b.slice(0, b.length())
    } else {
        null
    }
}

function _clone_media_part(media: root.MediaPart) -> root.MediaPart throws never {
    match (media) {
        own m: baml.media.Image => baml.media.Image {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        own m: baml.media.Audio => baml.media.Audio {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        own m: baml.media.Video => baml.media.Video {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        own m: baml.media.Pdf => baml.media.Pdf {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
    }
}

function _clone_prompt_message(msg: root.PromptMessage) -> root.PromptMessage throws never {
    own parts: root.PromptPart[] = [];
    for (own part in msg.parts) {
        if own delim: root.CacheDelimiter = part {
            parts.push(root.CacheDelimiter {
                args: _clone_json(delim.args),
            });
        } else if own media: root.MediaPart = part {
            parts.push(_clone_media_part(media));
        } else {
            parts.push(part);
        }
    }
    own metadata: map<string, baml.json.json> = {};
    for (own (k, v) in msg.metadata.entries()) {
        own _ = metadata.set(k, _clone_json(v));
    }
    root.PromptMessage {
        role: msg.role,
        content: msg.content,
        parts: parts,
        metadata: metadata,
    }
}

function _clone_json(value: baml.json.json) -> baml.json.json throws never {
    match (value) {
        own obj: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (k, v) in obj.entries()) {
                own _ = out.set(k, _clone_json(v));
            }
            out
        },
        own arr: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (own item in arr) {
                out.push(_clone_json(item));
            }
            out
        },
        _ => value,
    }
}

function _validate_and_clone_json(value: baml.json.json, what: string) -> baml.json.json
    throws never
{
    own encoded = baml.json.stringify(value) catch (_) {
        own baml.json.SerializationError { message, path } => {
            own detail = if (path == "") {
                message
            } else {
                message + ", at `" + path + "`"
            };
            baml.sys.panic(what + ": " + detail)
        },
    };
    baml.json.parse(encoded) catch (_) {
        own baml.json.ParseError { message } => { baml.sys.panic(what + ": " + message) },
    }
}

function _validate_and_clone_role_metadata(
    role_name: string,
    metadata: map<string, baml.json.json>,
) -> (map<string, baml.json.json>, bool) throws never {
    if (metadata.length() == 0) {
        return ({}, false);
    }
    own what = "the `metadata` of role `" + role_name + "`";
    own cloned = _validate_and_clone_json(metadata, what);
    own out: map<string, baml.json.json> = {};
    own synthetic = false;
    if own obj: map<string, baml.json.json> = cloned {
        for (own (k, v) in obj.entries()) {
            if (k == "__baml_synthetic_role") {
                synthetic = true;
            } else {
                own _ = out.set(k, v);
            }
        }
    }
    (out, synthetic)
}

function _validate_and_clone_cache_args(args: baml.json.json) -> baml.json.json throws never {
    if (args == null) {
        return null;
    }
    _validate_and_clone_json(args, "the `args` of an `ai.CacheDelimiter`")
}

function _push_text(parts: root.PromptPart[], text: string) -> void throws never {
    if (text == "") {
        return;
    }
    own n = parts.length();
    if (n > 0) {
        if own prev: string = parts[n - 1] {
            parts[n - 1] = prev + text;
            return;
        }
    }
    parts.push(text);
}

function _trim_leading_text(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own out: root.PromptPart[] = [];
    own done = false;
    for (own part in parts) {
        if (done) {
            out.push(part);
            continue;
        }
        if own text: string = part {
            own trimmed = text.trim_start();
            if (trimmed != "") {
                out.push(trimmed);
                done = true;
            }
        } else if own delim: root.CacheDelimiter = part {
            out.push(delim);
        } else {
            out.push(part);
            done = true;
        }
    }
    out
}

function _trim_trailing_text(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own rev: root.PromptPart[] = [];
    own done = false;
    own i = parts.length() - 1;
    while (i >= 0) {
        own part = parts[i];
        i -= 1;
        if (done) {
            rev.push(part);
            continue;
        }
        if own text: string = part {
            own trimmed = text.trim_end();
            if (trimmed != "") {
                rev.push(trimmed);
                done = true;
            }
        } else if own delim: root.CacheDelimiter = part {
            rev.push(delim);
        } else {
            rev.push(part);
            done = true;
        }
    }
    own out: root.PromptPart[] = [];
    own j = rev.length() - 1;
    while (j >= 0) {
        out.push(rev[j]);
        j -= 1;
    }
    out
}

function _merge_adjacent_parts(parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own out: root.PromptPart[] = [];
    for (own part in parts) {
        if own text: string = part {
            _push_text(out, text);
        } else {
            out.push(part);
        }
    }
    out
}

function _finalize_parts(raw: root.PromptPart[], trim: bool) -> root.PromptPart[] throws never {
    own parts = if (trim) {
        _trim_trailing_text(_trim_leading_text(raw))
    } else {
        raw
    };

    own has_media = false;
    for (own part in parts) {
        if (part is root.MediaPart) {
            has_media = true;
            break;
        }
    }

    if (has_media) {
        own trimmed: root.PromptPart[] = [];
        own run: root.PromptPart[] = [];
        for (own part in parts) {
            if (part is root.MediaPart) {
                own cleaned = _trim_trailing_text(_trim_leading_text(run));
                for (own item in cleaned) {
                    trimmed.push(item);
                }
                run = [];
                trimmed.push(part);
            } else {
                run.push(part);
            }
        }
        own tail = _trim_trailing_text(_trim_leading_text(run));
        for (own item in tail) {
            trimmed.push(item);
        }
        parts = trimmed;
    }

    own merged = _merge_adjacent_parts(parts);
    if (merged.length() == 0) {
        return [""];
    }
    merged
}

function _parts_to_text(parts: root.PromptPart[]) -> string throws never {
    own chunks: string[] = [];
    for (own part in parts) {
        if own text: string = part {
            chunks.push(text);
        } else if own media: root.MediaPart = part {
            chunks.push(_format_media_part(media));
        }
    }
    chunks.join("")
}

function _format_media_part(media: root.MediaPart) -> string throws never {
    own kind = match (media) {
        own _img: baml.media.Image => "image",
        own _aud: baml.media.Audio => "audio",
        own _vid: baml.media.Video => "video",
        own _pdf: baml.media.Pdf => "pdf",
    };
    own url: string? = match (media) {
        own m: baml.media.Image => m._url,
        own m: baml.media.Audio => m._url,
        own m: baml.media.Video => m._url,
        own m: baml.media.Pdf => m._url,
    };
    if own u: string = url {
        return kind + "::url(" + u + ", loaded=false)";
    }
    own held_b64: string? = match (media) {
        own m: baml.media.Image => m._base64,
        own m: baml.media.Audio => m._base64,
        own m: baml.media.Video => m._base64,
        own m: baml.media.Pdf => m._base64,
    };
    own held_bytes: uint8array? = match (media) {
        own m: baml.media.Image => m._bytes,
        own m: baml.media.Audio => m._bytes,
        own m: baml.media.Video => m._bytes,
        own m: baml.media.Pdf => m._bytes,
    };
    own b64 = if own text: string = held_b64 {
        text
    } else if own bytes: uint8array = held_bytes {
        bytes.to_base64()
    } else {
        ""
    };
    own byte_len = b64.byte_length();
    if (byte_len <= 10) {
        kind + "::base64(" + b64 + ", len=" + string.from(byte_len) + ")"
    } else {
        own char_len = b64.length();
        own start = b64.slice(0, 5);
        own end = b64.slice(char_len - 5, char_len);
        kind + "::base64(" + start + "..." + end + ", len=" + string.from(byte_len) + ")"
    }
}

function _extract_user_media_part(value: unknown) -> root.MediaPart? throws never {
    if own media: baml.media.Media = value {
        if own raw_mime: string = media._mime_type {
            own mime = raw_mime.trim().to_lower_case();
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

function _in_active(active: unknown[], value: unknown) -> bool throws never {
    for (own item in active) {
        if (item == value) {
            return true;
        }
    }
    false
}

function _quote_nested_string(text: string) -> string throws never {
    own wrapped = string.from([text]);
    if (wrapped != "[<...>]" && wrapped.length() >= 2) {
        return wrapped.slice(1, wrapped.length() - 1);
    }
    baml.json.stringify(text) catch (_) {
        baml.json.SerializationError => "\"" + text + "\"",
    }
}

function _nested_string(value: unknown) -> string throws never {
    if own text: string = value {
        return _quote_nested_string(text);
    }
    string.from(value)
}

function _short_class_name(qualified: string) -> string throws never {
    own base = if own lt: int = qualified.index_of("<") {
        qualified.slice(0, lt)
    } else {
        qualified
    };
    if own dot: int = base.last_index_of(".") {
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
    own n = fields.length();
    if (n == 0) {
        return actual == short_name;
    }
    own prefix = short_name + " { ";
    if (!actual.starts_with(prefix) || !actual.ends_with(" }")) {
        return false;
    }
    own chunks: string[] = [prefix];
    own i = 0;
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

function _contains_special(value: unknown, active: unknown[], depth: int) -> bool throws never {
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

    own ty = reflect.Type.of_value(value);
    if own arr_ty: reflect.Array = ty.as_array() {
        active.push(value);
        own found = _contains_special_array(arr_ty, value, active, depth);
        own _ = active.pop();
        return found;
    }
    if own map_ty: reflect.Map = ty.as_map() {
        active.push(value);
        own found = _contains_special_map(map_ty, value, active, depth);
        own _ = active.pop();
        return found;
    }
    if own tuple_ty: reflect.Tuple = ty.as_tuple() {
        active.push(value);
        own found = _contains_special_tuple(tuple_ty, value, active, depth);
        own _ = active.pop();
        return found;
    }
    if own cls: reflect.AnyClass = value {
        active.push(value);
        own found = _contains_special_class(cls, active, depth);
        own _ = active.pop();
        return found;
    }
    false
}

function _contains_special_array(
    arr_ty: reflect.Array,
    value: unknown,
    active: unknown[],
    depth: int,
) -> bool throws never {
    type E = arr_ty.element_type();
    if own arr: E[] = value {
        own n = arr.length();
        own i = 0;
        while (i < n) {
            own elem: unknown = arr[i];
            if (_contains_special(elem, active, depth + 1)) {
                return true;
            }
            i += 1;
        }
    }
    false
}

function _contains_special_map_typed<K, V>(value: unknown, active: unknown[], depth: int) -> bool
    throws never
{
    if own m: map<K, V> = value {
        own n = m.length();
        own i = 0;
        while (i < n) {
            if own pair: (K, V) = m._entry_at(i) {
                own k: unknown = pair.0;
                own v: unknown = pair.1;
                if (
                    _contains_special(k, active, depth + 1)
                        || _contains_special(v, active, depth + 1)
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
    active: unknown[],
    depth: int,
) -> bool throws never {
    type K = map_ty.key_type();
    type V = map_ty.value_type();
    _contains_special_map_typed<K, V>(value, active, depth)
}

function _contains_special_tuple(
    tuple_ty: reflect.Tuple,
    value: unknown,
    active: unknown[],
    depth: int,
) -> bool throws never {
    own n = tuple_ty.element_types().length();
    own i = 0;
    while (i < n) {
        own elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        if (_contains_special(elem, active, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

function _contains_special_class(cls: reflect.AnyClass, active: unknown[], depth: int) -> bool
    throws never
{
    own fields = cls.list_fields();
    own n = fields.length();
    own i = 0;
    while (i < n) {
        own field_val: unknown = fields[i].value<unknown>() catch (_) {
            reflect.errors.TypeMismatch => null,
        };
        if (_contains_special(field_val, active, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

function _render_value_to_parts(
    value: unknown,
    nested: bool,
    parts: root.PromptPart[],
    active: unknown[],
    depth: int,
) -> void throws never {
    if own text: string = value {
        if (nested) {
            _push_text(parts, _quote_nested_string(text));
        } else {
            _push_text(parts, text);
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
        _push_text(parts, string.from(value));
        return;
    }
    if own media: root.MediaPart = value {
        parts.push(_clone_media_part(media));
        return;
    }
    if own delim: root.CacheDelimiter = value {
        parts.push(root.CacheDelimiter {
            args: _validate_and_clone_cache_args(delim.args),
        });
        return;
    }

    if (!_contains_special(value, active, depth)) {
        _push_text(parts, string.from(value));
        return;
    }

    if (_in_active(active, value)) {
        _push_text(parts, "…");
        return;
    }

    own ty = reflect.Type.of_value(value);
    if own arr_ty: reflect.Array = ty.as_array() {
        active.push(value);
        _render_array_to_parts(arr_ty, value, parts, active, depth);
        own _ = active.pop();
        return;
    }
    if own map_ty: reflect.Map = ty.as_map() {
        active.push(value);
        _render_map_to_parts(map_ty, value, parts, active, depth);
        own _ = active.pop();
        return;
    }
    if own tuple_ty: reflect.Tuple = ty.as_tuple() {
        active.push(value);
        _render_tuple_to_parts(tuple_ty, value, parts, active, depth);
        own _ = active.pop();
        return;
    }
    if own class_ty: reflect.Class = ty.as_class() {
        if own cls: reflect.AnyClass = value {
            own short_name = _short_class_name(class_ty.name());
            own fields = cls.list_fields();
            own field_vals: unknown[] = [];
            own n = fields.length();
            own i = 0;
            while (i < n) {
                own fv: unknown = fields[i].value<unknown>() catch (_) {
                    reflect.errors.TypeMismatch => null,
                };
                field_vals.push(fv);
                i += 1;
            }

            if (ty.implements(reflect.Type.of<baml.ToString>())) {
                own actual = string.from(value);
                if (!_matches_structural_class_string(actual, short_name, fields, field_vals)) {
                    _push_text(parts, actual);
                    return;
                }
            }

            if own media: root.MediaPart = _extract_user_media_part(value) {
                parts.push(media);
                return;
            }

            active.push(value);
            if (n == 0) {
                _push_text(parts, short_name);
            } else {
                _push_text(parts, short_name + " { ");
                own j = 0;
                while (j < n) {
                    if (j > 0) {
                        _push_text(parts, ", ");
                    }
                    _push_text(parts, fields[j].name + ": ");
                    _render_value_to_parts(field_vals[j], true, parts, active, depth + 1);
                    j += 1;
                }
                _push_text(parts, " }");
            }
            own _ = active.pop();
            return;
        }
    }

    _push_text(parts, string.from(value));
}

function _render_array_to_parts(
    arr_ty: reflect.Array,
    value: unknown,
    parts: root.PromptPart[],
    active: unknown[],
    depth: int,
) -> void throws never {
    type E = arr_ty.element_type();
    if own arr: E[] = value {
        _push_text(parts, "[");
        own n = arr.length();
        own i = 0;
        while (i < n) {
            if (i > 0) {
                _push_text(parts, ", ");
            }
            own elem: unknown = arr[i];
            _render_value_to_parts(elem, true, parts, active, depth + 1);
            i += 1;
        }
        _push_text(parts, "]");
    } else {
        _push_text(parts, string.from(value));
    }
}

function _render_map_to_parts_typed<K, V>(
    value: unknown,
    parts: root.PromptPart[],
    active: unknown[],
    depth: int,
) -> void throws never {
    if own m: map<K, V> = value {
        _push_text(parts, "{");
        own n = m.length();
        own i = 0;
        while (i < n) {
            if own pair: (K, V) = m._entry_at(i) {
                if (i > 0) {
                    _push_text(parts, ", ");
                }
                own k: unknown = pair.0;
                own v: unknown = pair.1;
                _render_value_to_parts(k, true, parts, active, depth + 1);
                _push_text(parts, ": ");
                _render_value_to_parts(v, true, parts, active, depth + 1);
            }
            i += 1;
        }
        _push_text(parts, "}");
    } else {
        _push_text(parts, string.from(value));
    }
}

function _render_map_to_parts(
    map_ty: reflect.Map,
    value: unknown,
    parts: root.PromptPart[],
    active: unknown[],
    depth: int,
) -> void throws never {
    type K = map_ty.key_type();
    type V = map_ty.value_type();
    _render_map_to_parts_typed<K, V>(value, parts, active, depth)
}

function _render_tuple_to_parts(
    tuple_ty: reflect.Tuple,
    value: unknown,
    parts: root.PromptPart[],
    active: unknown[],
    depth: int,
) -> void throws never {
    own n = tuple_ty.element_types().length();
    _push_text(parts, "(");
    own i = 0;
    while (i < n) {
        if (i > 0) {
            _push_text(parts, ", ");
        }
        own elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        _render_value_to_parts(elem, true, parts, active, depth + 1);
        i += 1;
    }
    if (n == 1) {
        _push_text(parts, ",");
    }
    _push_text(parts, ")");
}

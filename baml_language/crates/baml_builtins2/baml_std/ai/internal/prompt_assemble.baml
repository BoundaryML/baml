function assemble_prompt(parts: string[], values: unknown[]) -> root.Prompt throws never {
    _assemble_prompt_impl(parts, values, false)
}

function _assemble_prompt_impl(
    parts: string[],
    values: unknown[],
    prepend_system: bool,
) -> root.Prompt throws never {
    own pending: _PendingMessage[] = [];
    own current_role: _PendingRole[] = [];
    if (prepend_system) {
        current_role.push(_PendingRole {
            name: "system",
            metadata: {},
            synthetic: true,
        });
    }
    own content: root.PromptPart[] = [];

    own parts_len = parts.length();
    own values_len = values.length();
    own index = 0;
    while (index < values_len) {
        if (index < parts_len) {
            _push_text(mut content, parts[index]);
        }

        borrow value = values[index];
        if borrow role: root.Role = value {
            own (meta, synthetic) = _validate_and_clone_role_metadata(role.name, role.metadata);
            own next_role = _PendingRole {
                name: role.name,
                metadata: own meta,
                synthetic: synthetic,
            };
            if own prev_role: _PendingRole = current_role.pop() {
                own flushed = content.take_all();
                pending.push(_PendingMessage {
                    role: own prev_role,
                    parts: own flushed,
                });
            }
            current_role.push(own next_role);
        } else {
            _render_value_to_parts(value, false, mut content, 0);
        }

        index += 1;
    }

    if (values_len < parts_len) {
        _push_text(mut content, parts[values_len]);
    }

    own out_messages: root.PromptMessage[] = [];
    if own last_role: _PendingRole = current_role.pop() {
        own flushed = content.take_all();
        pending.push(_PendingMessage {
            role: own last_role,
            parts: own flushed,
        });
        // Legacy renderer parity: when the prompt carries ANY authored role
        // marker, every message's content is edge-trimmed — including a
        // leading synthetic system chunk. A prompt with only the assembler's
        // synthetic system role keeps its rendered bytes untouched.
        own trim = false;
        for (borrow pm in pending) {
            if (!pm.role.synthetic) {
                trim = true;
                break;
            }
        }
        for (own pm in pending) {
            own _PendingMessage { role, parts } = pm;
            own _PendingRole { name, metadata, synthetic: _ } = role;
            own final_parts = _finalize_parts(own parts, trim);
            own rendered_content = _parts_to_text(final_parts);
            out_messages.push(root.PromptMessage {
                role: name,
                content: rendered_content,
                parts: own final_parts,
                metadata: own metadata,
            });
        }
    } else {
        own final_parts = _finalize_parts(own content, false);
        own rendered_content = _parts_to_text(final_parts);
        out_messages.push(root.PromptMessage {
            role: "",
            content: rendered_content,
            parts: own final_parts,
            metadata: {},
        });
    }

    root.Prompt {
        _messages: own out_messages,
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
    if borrow b: uint8array = bytes {
        b.slice(0, b.length())
    } else {
        null
    }
}

function _clone_media_part(media: root.MediaPart) -> root.MediaPart throws never {
    match (media) {
        borrow m: baml.media.Image => baml.media.Image {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        borrow m: baml.media.Audio => baml.media.Audio {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        borrow m: baml.media.Video => baml.media.Video {
            _url: m._url,
            _bytes: _clone_opt_bytes(m._bytes),
            _base64: m._base64,
            _mime_type: m._mime_type,
            _name: m._name,
        },
        borrow m: baml.media.Pdf => baml.media.Pdf {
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
    for (borrow part in msg.parts) {
        if borrow delim: root.CacheDelimiter = part {
            parts.push(root.CacheDelimiter {
                args: _clone_json(delim.args),
            });
        } else if borrow media: root.MediaPart = part {
            parts.push(_clone_media_part(media));
        } else if borrow text: string = part {
            parts.push(text);
        }
    }
    own metadata: map<string, baml.json.json> = {};
    for (own (k, v) in msg.metadata.entries()) {
        own _ = metadata.set(k, _clone_json(v));
    }
    root.PromptMessage {
        role: msg.role,
        content: msg.content,
        parts: own parts,
        metadata: own metadata,
    }
}

function _clone_json(value: baml.json.json) -> baml.json.json throws never {
    match (value) {
        borrow obj: map<string, baml.json.json> => {
            own out: map<string, baml.json.json> = {};
            for (own (k, v) in obj.entries()) {
                own _ = out.set(k, _clone_json(v));
            }
            out
        },
        borrow arr: baml.json.json[] => {
            own out: baml.json.json[] = [];
            for (borrow item in arr) {
                out.push(_clone_json(item));
            }
            out
        },
        null => null,
        borrow b: bool => b,
        borrow i: int => i,
        borrow bi: bigint => bi,
        borrow f: float => f,
        borrow s: string => s,
    }
}

function _validate_and_clone_json(value: baml.json.json, what: string) -> baml.json.json
    throws never
{
    own encoded = baml.json.stringify(value) catch (_) {
        baml.json.SerializationError { message, path } => {
            own detail = if (path == "") {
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
    if borrow obj: map<string, baml.json.json> = cloned {
        for (own (k, v) in obj.entries()) {
            if (k == "__baml_synthetic_role") {
                synthetic = true;
            } else {
                own _ = out.set(k, own v);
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

function _push_text(mut parts: root.PromptPart[], text: string) -> void throws never {
    if (text == "") {
        return;
    }
    own n = parts.length();
    if (n > 0) {
        own merged: string? = if borrow prev: string = parts[n - 1] {
            prev + text
        } else {
            null
        };
        if own combined: string = merged {
            parts[n - 1] = combined;
            return;
        }
    }
    parts.push(text);
}

function _trim_leading_text(own parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own out: root.PromptPart[] = [];
    own done = false;
    for (own part in parts) {
        if (done) {
            out.push(own part);
            continue;
        }
        if borrow text: string = part {
            own trimmed = text.trim_start();
            if (trimmed != "") {
                out.push(trimmed);
                done = true;
            }
        } else if own delim: root.CacheDelimiter = part {
            out.push(own delim);
        } else {
            out.push(own part);
            done = true;
        }
    }
    out
}

function _trim_trailing_text(own parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own rev: root.PromptPart[] = [];
    own done = false;
    while (parts.length() > 0) {
        if own part: root.PromptPart = parts.pop() {
            if (done) {
                rev.push(own part);
                continue;
            }
            if borrow text: string = part {
                own trimmed = text.trim_end();
                if (trimmed != "") {
                    rev.push(trimmed);
                    done = true;
                }
            } else if own delim: root.CacheDelimiter = part {
                rev.push(own delim);
            } else {
                rev.push(own part);
                done = true;
            }
        }
    }
    own out: root.PromptPart[] = [];
    while (rev.length() > 0) {
        if own item: root.PromptPart = rev.pop() {
            out.push(own item);
        }
    }
    out
}

function _merge_adjacent_parts(own parts: root.PromptPart[]) -> root.PromptPart[] throws never {
    own out: root.PromptPart[] = [];
    for (own part in parts) {
        if borrow text: string = part {
            _push_text(mut out, text);
        } else {
            out.push(own part);
        }
    }
    out
}

function _finalize_parts(own raw: root.PromptPart[], trim: bool) -> root.PromptPart[] throws never {
    own parts = if (trim) {
        _trim_trailing_text(_trim_leading_text(own raw))
    } else {
        raw
    };

    own has_media = false;
    for (borrow part in parts) {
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
                own cleaned = _trim_trailing_text(_trim_leading_text(run.take_all()));
                for (own item in cleaned) {
                    trimmed.push(own item);
                }
                trimmed.push(own part);
            } else {
                run.push(own part);
            }
        }
        own tail = _trim_trailing_text(_trim_leading_text(own run));
        for (own item in tail) {
            trimmed.push(own item);
        }
        own merged = _merge_adjacent_parts(own trimmed);
        if (merged.length() == 0) {
            return [""];
        }
        return merged;
    }

    own merged = _merge_adjacent_parts(own parts);
    if (merged.length() == 0) {
        return [""];
    }
    merged
}

function _parts_to_text(parts: root.PromptPart[]) -> string throws never {
    own chunks: string[] = [];
    for (borrow part in parts) {
        if borrow text: string = part {
            chunks.push(text);
        } else if borrow media: root.MediaPart = part {
            chunks.push(_format_media_part(media));
        }
    }
    chunks.join("")
}

function _format_media_part(media: root.MediaPart) -> string throws never {
    own kind = match (media) {
        borrow _img: baml.media.Image => "image",
        borrow _aud: baml.media.Audio => "audio",
        borrow _vid: baml.media.Video => "video",
        borrow _pdf: baml.media.Pdf => "pdf",
    };
    own url: string? = match (media) {
        borrow m: baml.media.Image => m._url,
        borrow m: baml.media.Audio => m._url,
        borrow m: baml.media.Video => m._url,
        borrow m: baml.media.Pdf => m._url,
    };
    if own u: string = url {
        return kind + "::url(" + u + ", loaded=false)";
    }
    own held_b64: string? = match (media) {
        borrow m: baml.media.Image => m._base64,
        borrow m: baml.media.Audio => m._base64,
        borrow m: baml.media.Video => m._base64,
        borrow m: baml.media.Pdf => m._base64,
    };
    own held_bytes: uint8array? = match (media) {
        borrow m: baml.media.Image => _clone_opt_bytes(m._bytes),
        borrow m: baml.media.Audio => _clone_opt_bytes(m._bytes),
        borrow m: baml.media.Video => _clone_opt_bytes(m._bytes),
        borrow m: baml.media.Pdf => _clone_opt_bytes(m._bytes),
    };
    own b64 = if own text: string = held_b64 {
        text
    } else if borrow bytes: uint8array = held_bytes {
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
    if borrow media: baml.media.Media = value {
        if borrow raw_mime: string = media._mime_type {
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
    if borrow text: string = value {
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
        borrow fv: unknown = fields[i].value<unknown>() catch (_) {
            reflect.errors.TypeMismatch => null,
        };
        chunks.push(_nested_string(fv));
        i += 1;
    }
    chunks.push(" }");
    actual == chunks.join("")
}

function _contains_special(value: unknown, depth: int) -> bool throws never {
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
    if (depth > 64) {
        return false;
    }

    own ty = reflect.Type.of_value(value);
    if borrow arr_ty: reflect.Array = ty.as_array() {
        return _contains_special_array(arr_ty, value, depth);
    }
    if borrow map_ty: reflect.Map = ty.as_map() {
        return _contains_special_map(map_ty, value, depth);
    }
    if borrow tuple_ty: reflect.Tuple = ty.as_tuple() {
        return _contains_special_tuple(tuple_ty, value, depth);
    }
    if borrow cls: reflect.AnyClass = value {
        return _contains_special_class(cls, depth);
    }
    false
}

function _contains_special_array(
    arr_ty: reflect.Array,
    value: unknown,
    depth: int,
) -> bool throws never {
    let type E = arr_ty.element_type();
    if borrow arr: E[] = value {
        own n = arr.length();
        own i = 0;
        while (i < n) {
            borrow elem: unknown = arr[i];
            if (_contains_special(elem, depth + 1)) {
                return true;
            }
            i += 1;
        }
    }
    false
}

function _contains_special_map_typed<K, V>(
    value: unknown,
    depth: int,
) -> bool throws never {
    if borrow m: map<K, V> = value {
        own n = m.length();
        own i = 0;
        while (i < n) {
            if borrow pair: (K, V) = m._entry_at(i) {
                borrow k: unknown = pair.0;
                borrow v: unknown = pair.1;
                if (_contains_special(k, depth + 1) || _contains_special(v, depth + 1)) {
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
    depth: int,
) -> bool throws never {
    let type K = map_ty.key_type();
    let type V = map_ty.value_type();
    _contains_special_map_typed<K, V>(value, depth)
}

function _contains_special_tuple(
    tuple_ty: reflect.Tuple,
    value: unknown,
    depth: int,
) -> bool throws never {
    own n = tuple_ty.element_types().length();
    own i = 0;
    while (i < n) {
        borrow elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        if (_contains_special(elem, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

function _contains_special_class(
    cls: reflect.AnyClass,
    depth: int,
) -> bool throws never {
    borrow fields = cls.list_fields();
    own n = fields.length();
    own i = 0;
    while (i < n) {
        borrow field_val: unknown = fields[i].value<unknown>() catch (_) {
            reflect.errors.TypeMismatch => null,
        };
        if (_contains_special(field_val, depth + 1)) {
            return true;
        }
        i += 1;
    }
    false
}

function _render_value_to_parts(
    value: unknown,
    nested: bool,
    mut parts: root.PromptPart[],
    depth: int,
) -> void throws never {
    if borrow text: string = value {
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
    if borrow media: root.MediaPart = value {
        parts.push(_clone_media_part(media));
        return;
    }
    if borrow delim: root.CacheDelimiter = value {
        parts.push(root.CacheDelimiter {
            args: _validate_and_clone_cache_args(delim.args),
        });
        return;
    }

    if (!_contains_special(value, depth)) {
        _push_text(mut parts, string.from(value));
        return;
    }

    if (depth > 64) {
        _push_text(mut parts, "…");
        return;
    }

    own ty = reflect.Type.of_value(value);
    if borrow arr_ty: reflect.Array = ty.as_array() {
        _render_array_to_parts(arr_ty, value, mut parts, depth);
        return;
    }
    if borrow map_ty: reflect.Map = ty.as_map() {
        _render_map_to_parts(map_ty, value, mut parts, depth);
        return;
    }
    if borrow tuple_ty: reflect.Tuple = ty.as_tuple() {
        _render_tuple_to_parts(tuple_ty, value, mut parts, depth);
        return;
    }
    if borrow class_ty: reflect.Class = ty.as_class() {
        if borrow cls: reflect.AnyClass = value {
            own short_name = _short_class_name(class_ty.name());
            borrow fields = cls.list_fields();
            own n = fields.length();

            if (ty.implements(reflect.Type.of<baml.ToString>())) {
                own actual = string.from(value);
                if (!_matches_structural_class_string(actual, short_name, fields)) {
                    _push_text(mut parts, actual);
                    return;
                }
            }

            if own media: root.MediaPart = _extract_user_media_part(value) {
                parts.push(own media);
                return;
            }

            if (n == 0) {
                _push_text(mut parts, short_name);
            } else {
                _push_text(mut parts, short_name + " { ");
                own j = 0;
                while (j < n) {
                    if (j > 0) {
                        _push_text(mut parts, ", ");
                    }
                    _push_text(mut parts, fields[j].name + ": ");
                    borrow fv: unknown = fields[j].value<unknown>() catch (_) {
                        reflect.errors.TypeMismatch => null,
                    };
                    _render_value_to_parts(fv, true, mut parts, depth + 1);
                    j += 1;
                }
                _push_text(mut parts, " }");
            }
            return;
        }
    }

    _push_text(mut parts, string.from(value));
}

function _render_array_to_parts(
    arr_ty: reflect.Array,
    value: unknown,
    mut parts: root.PromptPart[],
    depth: int,
) -> void throws never {
    let type E = arr_ty.element_type();
    if borrow arr: E[] = value {
        _push_text(mut parts, "[");
        own n = arr.length();
        own i = 0;
        while (i < n) {
            if (i > 0) {
                _push_text(mut parts, ", ");
            }
            borrow elem: unknown = arr[i];
            _render_value_to_parts(elem, true, mut parts, depth + 1);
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
    depth: int,
) -> void throws never {
    if borrow m: map<K, V> = value {
        _push_text(mut parts, "{");
        own n = m.length();
        own i = 0;
        while (i < n) {
            if borrow pair: (K, V) = m._entry_at(i) {
                if (i > 0) {
                    _push_text(mut parts, ", ");
                }
                borrow k: unknown = pair.0;
                borrow v: unknown = pair.1;
                _render_value_to_parts(k, true, mut parts, depth + 1);
                _push_text(mut parts, ": ");
                _render_value_to_parts(v, true, mut parts, depth + 1);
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
    depth: int,
) -> void throws never {
    let type K = map_ty.key_type();
    let type V = map_ty.value_type();
    _render_map_to_parts_typed<K, V>(value, mut parts, depth)
}

function _render_tuple_to_parts(
    tuple_ty: reflect.Tuple,
    value: unknown,
    mut parts: root.PromptPart[],
    depth: int,
) -> void throws never {
    own n = tuple_ty.element_types().length();
    _push_text(mut parts, "(");
    own i = 0;
    while (i < n) {
        if (i > 0) {
            _push_text(mut parts, ", ");
        }
        borrow elem: unknown = reflect.Tuple.get_element(value, i) catch (_) {
            reflect.errors.InvalidArgument => null,
        };
        _render_value_to_parts(elem, true, mut parts, depth + 1);
        i += 1;
    }
    if (n == 1) {
        _push_text(mut parts, ",");
    }
    _push_text(mut parts, ")");
}

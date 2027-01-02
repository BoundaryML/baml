function _media_shape(t: reflect.Type) -> string {
    if (t == image.type()) {
        return "one:image";
    }
    if (t == audio.type()) {
        return "one:audio";
    }
    if (t == video.type()) {
        return "one:video";
    }
    if (t == pdf.type()) {
        return "one:pdf";
    }
    if (t == reflect.Type.of<image?>()) {
        return "opt:image";
    }
    if (t == reflect.Type.of<audio?>()) {
        return "opt:audio";
    }
    if (t == reflect.Type.of<video?>()) {
        return "opt:video";
    }
    if (t == reflect.Type.of<pdf?>()) {
        return "opt:pdf";
    }
    if (t == reflect.Type.of<image[]>() || t == reflect.Type.of<image[]?>()) {
        return "list:image";
    }
    if (t == reflect.Type.of<(string | image)[]>() || t == reflect.Type.of<(string | image)[]?>()) {
        return "mixedlist:image";
    }
    if (t == reflect.Type.of<string | image>() || t == reflect.Type.of<(string | image)?>()) {
        return "mixed:image";
    }
    ""
}

function _media_envelope(m: root.content.Media) -> baml.json.json {
    baml.json.from(m.media) catch_all (e) {
        _ => {
            own message = e.to_string();
            throw baml.errors.UnknownError {
                data: own e,
                message: [message],
            };
        },
    }
}

function _media_of_kind(turn: root.ModelTurn, kind: string) -> baml.json.json[] {
    own out: baml.json.json[] = [];
    for (borrow b in turn.content) {
        if borrow m: root.content.Media = b {
            if (m.kind() == kind) {
                out.push(_media_envelope(m));
            }
        }
    }
    out
}

function _media_mixed_parts(turn: root.ModelTurn) -> baml.json.json[] {
    own items: baml.json.json[] = [];
    for (borrow b in turn.content) {
        match (b) {
            borrow t: root.content.Text => {
                if (t.text.trim() != "") {
                    items.push(t.text);
                }
                null
            },
            borrow m: root.content.Media => {
                if (m.kind() == "image") {
                    items.push(_media_envelope(m));
                }
                null
            },
            _ => null,
        };
    }
    items
}

function _media_all_text(items: baml.json.json[]) -> bool {
    for (borrow i in items) {
        if (!(i is string)) {
            return false;
        }
    }
    true
}

function _media_join_text(items: baml.json.json[]) -> baml.json.json {
    own out = "";
    for (borrow i in items) {
        if borrow s: string = i {
            out += s;
        }
    }
    out
}

function _media_reject_mixed(turn: root.ModelTurn, kind: string, provider: string) -> void {
    own unexpected = 0;
    for (borrow b in turn.content) {
        match (b) {
            borrow m: root.content.Media => {
                if (m.kind() != kind) {
                    unexpected = unexpected + 1;
                }
                null
            },
            borrow t: root.content.Text => {
                if (t.text.trim() != "") {
                    unexpected = unexpected + 1;
                }
                null
            },
            _ => null,
        };
    }
    if (unexpected > 0) {
        throw root.errors.ParseFailed {
            provider: provider,
            raw_output: `Expected only ${kind} output parts, got ${unexpected} non-${kind} part(s). Use a text/image union return type to preserve mixed outputs.`,
        };
    }
}

function strip_kind_prefix(id: string) -> string {
    let out = id;
    if let idx: int = id.index_of(":") {
        out = id.slice(idx + 1, id.length());
    }
    out
}

function last_segment(path: string) -> string {
    let cut = -1;
    let i = 0;
    while (i < path.length()) {
        if (path.at(i) == ".") {
            cut = i;
        }
        i += 1;
    }
    path.slice(cut + 1, path.length())
}

function normalize_ty_display(display: string) -> string {
    match (display) {
        "baml.Int" => "int",
        "baml.Bigint" => "bigint",
        "baml.Float" => "float",
        "baml.Bool" => "bool",
        "baml.Null" => "null",
        "baml.String" => "string",
        "baml.Uint8Array" => "uint8array",
        "baml.media.Image" => "image",
        "baml.media.Audio" => "audio",
        "baml.media.Video" => "video",
        "baml.media.Pdf" => "pdf",
        "baml.Array" => "T[]",
        "baml.Map" => "map<K, V>",
        _ => display,
    }
}

function type_display_name(qualified: string) -> string {
    let normalized = normalize_ty_display(qualified);
    if (normalized != qualified) {
        normalized
    } else {
        last_segment(qualified)
    }
}

function is_static_member(sig: ExportSignature?) -> bool {
    let out = false;
    if let s: ExportSignature = sig {
        if (s.params.length() == 0) {
            out = true;
        } else {
            if let first: ExportParam = s.params.at(0) {
                out = first.name != "self";
            }
        }
    }
    out
}

/// Rename a class field or enum variant on the JSON wire (`@baml.json.Rename(key = "wire_key")`).
///
/// Fields that share a key all read its value, except in a `Fallback` class, which
/// reads none. Writing JSON fails if two of them are written.
class Rename {
    key: string,

    implements reflect.Tag {}

    implements reflect.FieldTag {
        function build_tag(key: string = "") -> Self throws never {
            Rename { key: key }
        }
    }

    implements reflect.VariantTag {
        function build_tag(key: string = "") -> Self throws never {
            Rename { key: key }
        }
    }
}

/// Inline a field's keys into the enclosing JSON object (`@baml.json.Flatten`).
///
/// If another field that is written has the same key, that field is written and
/// the map's entry is left out.
class Flatten {
    implements reflect.Tag {}

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Flatten {}
        }
    }
}

/// Mark a field as the JSON union fallback arm (`@baml.json.Fallback`).
class Fallback {
    implements reflect.Tag {}

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Fallback {}
        }
    }
}

/// Omit `null`-valued fields when encoding a class to JSON (`@baml.json.OmitNulls`).
class OmitNulls {
    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            OmitNulls {}
        }
    }
}

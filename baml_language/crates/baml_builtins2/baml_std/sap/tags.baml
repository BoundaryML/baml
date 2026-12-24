/// Override the wire/prompt name shown to an LLM (`@sap.Alias(name = "name")` / `@@sap.Alias(name = "name")`).
class Alias {
    name: string,

    /// (internal) Construct an `Alias` tag instance for runtime-minted metadata.
    function _build(name: string) -> Alias throws never {
        Alias { name: name }
    }

    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag(name: string = "") -> Self throws never {
            Alias { name: name }
        }
    }

    implements reflect.FieldTag {
        function build_tag(name: string = "") -> Self throws never {
            Alias { name: name }
        }
    }

    implements reflect.EnumTag {
        function build_tag(name: string = "") -> Self throws never {
            Alias { name: name }
        }
    }

    implements reflect.VariantTag {
        function build_tag(name: string = "") -> Self throws never {
            Alias { name: name }
        }
    }
}

/// Attach a prompt description shown to an LLM (`@sap.Description(text = "...")` / `@@sap.Description(text = "...")`).
class Description {
    text: string,

    /// (internal) Construct a `Description` tag instance for runtime-minted metadata.
    function _build(text: string) -> Description throws never {
        Description { text: text }
    }

    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag(text: string = "") -> Self throws never {
            Description { text: text }
        }
    }

    implements reflect.FieldTag {
        function build_tag(text: string = "") -> Self throws never {
            Description { text: text }
        }
    }

    implements reflect.EnumTag {
        function build_tag(text: string = "") -> Self throws never {
            Description { text: text }
        }
    }

    implements reflect.VariantTag {
        function build_tag(text: string = "") -> Self throws never {
            Description { text: text }
        }
    }
}

/// Exclude a class field or enum variant from LLM prompts, schemas, and SAP parsing (`@sap.Skip`).
class Skip {
    /// (internal) Construct a `Skip` tag instance for runtime-minted metadata.
    function _build() -> Skip throws never {
        Skip {}
    }

    implements reflect.Tag {}

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Skip {}
        }
    }

    implements reflect.VariantTag {
        function build_tag() -> Self throws never {
            Skip {}
        }
    }
}

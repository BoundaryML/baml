/// Override the wire/prompt name shown to an LLM (`@sap.Alias(name = "name")` / `@@sap.Alias(name = "name")`).
class Alias {
    name: string,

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

/// Case transformation applied to exported host SDK identifiers.
type RenameCase = "camelCase" | "PascalCase" | "snake_case";

/// Mark a declaration for export by `baml bridge build` (`@baml.bridge.Export`).
class Export {
    fields: bool?,
    visible: bool?,
    name: string?,
    rename: RenameCase?,
    rename_all: RenameCase?,

    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag(
            fields: bool? = null,
            name: string? = null,
            rename: RenameCase? = null,
            rename_all: RenameCase? = null,
        ) -> Self throws never {
            Export {
                fields: fields,
                visible: null,
                name: name,
                rename: rename,
                rename_all: rename_all,
            }
        }
    }

    implements reflect.FieldTag {
        function build_tag(
            visible: bool? = null,
            name: string? = null,
            rename: RenameCase? = null,
        ) -> Self throws never {
            Export {
                fields: null,
                visible: visible,
                name: name,
                rename: rename,
                rename_all: null,
            }
        }
    }

    implements reflect.EnumTag {
        function build_tag(
            name: string? = null,
            rename: RenameCase? = null,
            rename_all: RenameCase? = null,
        ) -> Self throws never {
            Export {
                fields: null,
                visible: null,
                name: name,
                rename: rename,
                rename_all: rename_all,
            }
        }
    }

    implements reflect.VariantTag {
        function build_tag(name: string? = null, rename: RenameCase? = null) -> Self throws never {
            Export {
                fields: null,
                visible: null,
                name: name,
                rename: rename,
                rename_all: null,
            }
        }
    }

    implements reflect.FunctionTag {
        function build_tag(name: string? = null, rename: RenameCase? = null) -> Self throws never {
            Export {
                fields: null,
                visible: null,
                name: name,
                rename: rename,
                rename_all: null,
            }
        }
    }
}

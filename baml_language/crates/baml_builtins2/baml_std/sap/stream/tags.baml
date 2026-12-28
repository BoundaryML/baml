/// Hold a class or field back until its value is complete during streaming (`@sap.stream.Done`).
class Done {
    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            Done {}
        }
    }

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Done {}
        }
    }
}

/// Require a field to be present before yielding its enclosing class during streaming (`@sap.stream.MustExist`).
class MustExist {
    implements reflect.Tag {}

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            MustExist {}
        }
    }
}

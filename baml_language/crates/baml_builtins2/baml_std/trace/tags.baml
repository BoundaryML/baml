/// Withhold a class or field value from trace spans and telemetry records (`@trace.Redact` / `@@trace.Redact`).
class Redact {
    implements reflect.Tag {}

    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            Redact {}
        }
    }

    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            Redact {}
        }
    }
}

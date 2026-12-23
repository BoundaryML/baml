// A type that implements `baml.ToJson` or `baml.FromJson` itself ignores its
// `@json` attributes, so the attributes are an error. Each type is its own case.

// A field attribute on a class with an inline `ToJson` override.
class FieldRenameWithToJson {
    a: string @json.rename("b"),
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            baml.json.from(self.a)
        }
    }
}

// A class attribute on a class with an inline `ToJson` override.
class OmitNullsWithToJson {
    a: string,
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            baml.json.from(self.a)
        }
    }
    @@json.omit_nulls
}

// A `FromJson` override in a separate implements block.
class FieldRenameWithFromJson { a: string @json.rename("b") }
implements baml.FromJson for FieldRenameWithFromJson {
    function from_json(j: baml.json.json) -> Self { FieldRenameWithFromJson { a: "x" } }
}

// An override of one instantiation counts.
class OverriddenBox<T> { a: T @json.rename("b") }
implements baml.ToJson for OverriddenBox<string> {
    function to_json(self) -> baml.json.json { "x" }
}

// An enum with an override cannot rename its variants.
enum OverriddenMode { Fast @json.rename("fast") }
implements baml.ToJson for OverriddenMode {
    function to_json(self) -> baml.json.json { "x" }
}

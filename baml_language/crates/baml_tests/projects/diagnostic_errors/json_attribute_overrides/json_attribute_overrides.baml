// A type that implements `baml.ToJson` or `baml.FromJson` itself ignores its
// `@json` attributes, so the attributes are an error. Each type is its own case.

// A field attribute on a class with an inline `ToJson` override.
class FieldRenameWithToJson {
    @baml.json.Rename(key = "b")
    a: string,
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            baml.json.from(self.a)
        }
    }
}

// A class attribute on a class with an inline `ToJson` override.
@baml.json.OmitNulls
class OmitNullsWithToJson {
    a: string,
    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            baml.json.from(self.a)
        }
    }
}

// A `FromJson` override in a separate implements block.
class FieldRenameWithFromJson { @baml.json.Rename(key = "b") a: string }
implements baml.FromJson for FieldRenameWithFromJson {
    function from_json(j: baml.json.json) -> Self { FieldRenameWithFromJson { a: "x" } }
}

// An override of one instantiation counts.
class OverriddenBox<T> { @baml.json.Rename(key = "b") a: T }
implements baml.ToJson for OverriddenBox<string> {
    function to_json(self) -> baml.json.json { "x" }
}

// An enum with an override cannot rename its variants.
enum OverriddenMode { @baml.json.Rename(key = "fast") Fast }
implements baml.ToJson for OverriddenMode {
    function to_json(self) -> baml.json.json { "x" }
}

// Two fields or variants cannot share a JSON key. Each type is its own case.

// Two renames to one key.
class TwoRenamesToOneKey { a: string @baml.json.Rename("k"), b: string @baml.json.Rename("k") }

// A rename to another field's declared name.
class RenameToFieldName { a: string @baml.json.Rename("b"), b: string }

// Two variant renames to one key.
enum TwoVariantRenamesToOneKey { A @baml.json.Rename("k") B @baml.json.Rename("k") }

// Under aliased names, `@alias` and `@json.rename` give `a` and `b` one key.
class AliasAndRenameToOneKey { a: string @sap.Alias("x"), b: string @baml.json.Rename("x") }
enum VariantAliasAndRenameToOneKey { A @sap.Alias("x") B @baml.json.Rename("x") }

// Two fields or variants cannot share a JSON key. Each type is its own case.

// Two renames to one key.
class TwoRenamesToOneKey { a: string @json.rename("k"), b: string @json.rename("k") }

// A rename to another field's declared name.
class RenameToFieldName { a: string @json.rename("b"), b: string }

// Two variant renames to one key.
enum TwoVariantRenamesToOneKey { A @json.rename("k") B @json.rename("k") }

// Under aliased names, `@alias` and `@json.rename` give `a` and `b` one key.
class AliasAndRenameToOneKey { a: string @alias("x"), b: string @json.rename("x") }
enum VariantAliasAndRenameToOneKey { A @alias("x") B @json.rename("x") }

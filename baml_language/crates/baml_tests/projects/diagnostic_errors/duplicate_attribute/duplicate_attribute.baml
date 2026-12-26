// E0014 (DuplicateAttribute): a single-valued schema attribute (`@alias`,
// `@description`, `@sap.Skip`) may appear at most once on one declaration. Today a
// repeat is silently accepted and the last write wins, discarding the earlier
// ones — every case below must now be rejected (Linear B-648).
//
// A single field with two `@alias` collapses to ONE effective serialized key,
// so the cross-field E0149 (DuplicateFieldAlias) check never fires here; only
// E0014 should be reported (no double-reporting).

// Case 1: two `@alias` on one class field.
class TwoFieldAlias {
  a string @sap.Alias(name = "first") @sap.Alias(name = "second")
}

// Case 2: two `@description` on one class field.
class TwoFieldDescription {
  a string @sap.Description(text = "first") @sap.Description(text = "second")
}

// Case 3: two `@alias` on a single enum variant.
enum TwoVariantAlias {
  ACTIVE @sap.Alias(name = "on") @sap.Alias(name = "enabled")
  INACTIVE
}

// ─── Controls: none of these must be flagged with E0014 ──────────────────────

// A single `@alias` is fine.
class SingleAlias {
  a string @sap.Alias(name = "only")
}

// `@alias` and `@description` together are two different attributes — fine.
class AliasAndDescription {
  a string @sap.Alias(name = "id") @sap.Description(text = "the identifier")
}

// A single `@alias` on a variant is fine.
enum SingleVariantAlias {
  RED @sap.Alias(name = "r")
  BLUE
}

// Two or more class fields that serialize to the same JSON key produce an
// unsatisfiable schema (B-615): `ctx.output_format()` renders duplicate keys and
// a required shadowed field can never be parsed. Each of these classes must be
// rejected with E0149.

// Case 1: two fields share the same @alias value.
class AliasVsAlias {
  a string @sap.Alias("x")
  b string @sap.Alias("x")
}

// Case 2: a field's declared name equals another field's @alias.
class NameVsAlias {
  x string
  b string @sap.Alias("x")
}

// Case 3: three fields collapse onto one key via a mix of the above.
class TripleCollision {
  first string @sap.Alias("shared")
  second string @sap.Alias("shared")
  shared string
}

// ─── Controls: these must NOT be flagged ─────────────────────────────────────

// A field whose alias equals its OWN name is fine (single occupant of key `a`).
class AliasEqualsOwnName {
  a string @sap.Alias("a")
  b string
}

// A @sap.Skip'd field is excluded from the schema, so it cannot collide.
class SkippedDoesNotCollide {
  a string @sap.Alias("x")
  b string @sap.Alias("x") @sap.Skip
}

// Distinct aliases, distinct names — no collision.
class AllDistinct {
  a string @sap.Alias("alpha")
  b string @sap.Alias("beta")
  c string
}

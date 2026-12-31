// Attributes are a fixed vocabulary: a name the language does not define is
// an error at the position it was written, never a pass-through annotation.

@vendor.tag
class Person {
  @custom("field-extra")
  name: string
}

@custom("enum-extra")
enum Color {
  @custom("variant-extra")
  Red
}

// Nothing applies to an interface or its fields.
@custom
interface Shaped {
  @custom
  label: string
}

// A type alias takes no attributes at all.
@custom
type Alias = string

@internal.uses(vm)
function helper(value: string) -> string {
  value
}

// A known attribute with the wrong argument shape stores nothing.
class Malformed {
  @description
  a: string
  @description(unquoted)
  b: string
  @skip("why")
  c: string
}

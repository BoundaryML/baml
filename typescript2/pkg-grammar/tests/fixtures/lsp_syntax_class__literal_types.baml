class TestLiterals {
  a: "SingleLiteral"
  b: "Field" | "With" | "Multiple" | "Literals"
  @description("Description")
  c: "Field" | "With" | "Some"
  d: 2 | 3
  e: "Optional"?
  f: 2 | "SomeString"
  g: "boolean" | true | false
}

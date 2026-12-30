class Test {
  @alias("closed string")
  field1: string
  @alias("unclosed string
  field2: string
  @alias("another closed string")  // Should still parse this
  field3: string
}

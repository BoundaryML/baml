// Test nested quote handling in strings
class NestedQuotes {
  @alias("He said 'hello'")
  single_in_double: string
  @alias('She said "hello"')
  double_in_single: string
  @alias("The \"quote\" is here")
  escaped_in_escaped: string
  @description("It's \"really\" 'complex'")
  complex_nesting: string
  @alias("{\"key\": \"value\"}")
  json_like: string
}

// Test quotes in template strings
function FormatMessage(name: string) -> string {
  `
    Generate a message for "${name}"
    Include quotes like: "Welcome, '${name}'!"
  `
}

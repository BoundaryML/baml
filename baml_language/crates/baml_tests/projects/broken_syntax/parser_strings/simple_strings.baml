// Test basic string parsing in attributes and types
class Messages {
  @alias("hello")
  greeting: string
  @description("")
  empty: string
  @alias("hello world")
  with_spaces: string
  @description("line1\nline2\ttab")
  with_escapes: string
  @alias("She said \"hello\"")
  with_quotes: string
}

// String literal union types
function GetRole() -> "admin" | "user" | "guest" {
  return "user";
}

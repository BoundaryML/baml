// Test raw string parsing in expressions
function RawStrings() -> string[] {
  [
    r"raw string",
    r"no \d escapes",
    r"
    This is a multiline
    raw string with #hashes#
  ",
  ]
}

function ProcessText(input: string) -> string {
  `
    Process the following text:
    ${input}
    
    Return the processed result.
  `
}

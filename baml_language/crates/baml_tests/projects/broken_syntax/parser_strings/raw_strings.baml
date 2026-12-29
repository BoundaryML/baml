// Test raw string parsing in prompts and descriptions
class RawStrings {
  @description(#"raw string"#)
  simple string
  @description(#"contains "quotes" easily"#)
  with_quotes string
  @description(##"contains #"hash"# inside"##)
  multi_hash string
  @description(###"
    This is a multiline
    raw string with "quotes"
    and #hashes#
  "###)
  multiline string
}

function ProcessText(input: string) -> string {
  `
    Process the following text:
    ${input}
    
    Return the processed result.
  `
}

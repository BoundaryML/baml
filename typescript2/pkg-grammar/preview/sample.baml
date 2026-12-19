class Resume {
  name string
  skills string[]
}

function ExtractResume(text: string) -> Resume {
  client "openai/gpt-4o"
  prompt #"
    Extract from: {{ text }}
  "#
}

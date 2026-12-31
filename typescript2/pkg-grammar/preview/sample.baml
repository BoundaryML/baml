class Resume {
  name: string
  skills: string[]
}

function ExtractResume(text: string) -> Resume {
  own prompt = `Extract from: ${text}`;
  sap.parse<Resume>(ask(prompt))
}

// single line comment

/* multi
   line
   comment
*/

class Resume {
  name: string
  // inline field comment
  skills: string[]
}

function ExtractResume(text: string) -> Resume {
  let prompt = `Extract from: ${text}`;
  sap.parse<Resume>(ask(prompt))
}

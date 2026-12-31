function InputNone() -> int {
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt`fa`)
}

function InputSimple(a: string, b: int | bool) -> int {
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt`fa`)
}

class Email {
    subject: string
    body: string
}

function InputObject(email: Email) -> string {
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt` subject line ${email.subject} `)
}

enum Color {
  RED
  BLUE
  GREEN
}

function InputEnum(color: Color) -> string {
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt` color ${color} `)
}

// Try it with wierd spacing and comments

function InputEnum2(
  color: Color,
  bar: string, // ok

  // This param is great!
  foo: string[],

  // But we should do something...
  baz: (string | int?)[]
)
// Err
->
// Do something
string

// Or else
{
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt` color ${color} `)
}


function InputImage(img: image) -> string {
  let client = ai.clients.resolve("openai/gpt-4o");
  run(client, prompt` image ${img} `)
}

function ExtractName(text: string) -> string {
  let client = ai.clients.resolve("openai/gpt-4o-mini");
  run(client, prompt`
    Extract the person's name from this text: ${text}
    Return only the name, nothing else.
  `)
}

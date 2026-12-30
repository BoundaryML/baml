class Input {
  text: string
}

const GPT4 = openai.ResponsesClient.new(model = "gpt-4");

function Summarize(input: Input) -> string {
  let client = GPT4;
  run(client, prompt`
    Summarize: ${input.text}
  `)
}

test "BasicTest" {
  Summarize(Input { text: "Hello world" })
}

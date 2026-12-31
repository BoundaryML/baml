class Input {
  text: string
}

global GPT4 = openai.ResponsesClient.new(model = "gpt-4");

function Summarize(input: Input) -> string {
  own client = GPT4;
  run(client, prompt`
    Summarize: ${input.text}
  `)
}

test "BasicTest" {
  Summarize(Input { text: "Hello world" })
}

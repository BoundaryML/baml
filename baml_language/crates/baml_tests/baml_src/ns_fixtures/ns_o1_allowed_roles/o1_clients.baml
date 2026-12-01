// o1-family model names construct clients cleanly alongside standard models.
// Each client handles roles when building its request.

const O1Client = openai.ResponsesClient.new(
    model = "o1",
    api_key = "sk-test",
);

const O1MiniClient = openai.ResponsesClient.new(
    model = "o1-mini",
    api_key = "sk-test",
);

const Gpt4oClient = openai.ResponsesClient.new(
    model = "gpt-4o",
    api_key = "sk-test",
);

function AskO1(question: string) -> string {
    client: O1Client
    prompt: `${question}`
}

function AskGpt4o(question: string) -> string {
    client: Gpt4oClient
    prompt: `${question}`
}

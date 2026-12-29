// Functions declared by a `client` / `prompt` / `tools` body, and the `F@…`
// companions they generated, were removed. Each use reports E0098 once and
// nothing else follows from it.

function Declared(name: string) -> string {
    client: "openai/gpt-4o"
    prompt: `Hello ${name} ${ctx.output_format()}`
}

function WithTools(name: string) -> string {
    client: "openai/gpt-4o"
    tools: [Helper]
    prompt: `Hello ${name}`
}

function PromptFirst(name: string) -> string {
    prompt: #"Hello {{ name }}"#
    client: "openai/gpt-4o"
}

function Helper(name: string) -> string {
    name
}

class Greeter {
    function Greet(self, name: string) -> string {
        client: "openai/gpt-4o"
        prompt: `Hello ${name}`
    }
}

// A removed declaration still declares the function.
function CallsOne() -> string {
    Declared("Ada")
}

function Companions() -> int {
    let _spec = Declared@spec("Ada");
    let _stream = Declared@stream("Ada");
    let _parsed = Declared@parse("hello");
    0
}

// `client`, `prompt` and `tools` are ordinary names.
function OrdinaryNames(client: string, prompt: string, tools: string[]) -> string {
    client + prompt + tools.join(",")
}

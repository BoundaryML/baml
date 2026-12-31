class Hello {
  message: string
}

function setup() -> Hello {
  Hello { message: "Hello, World!" }
}

function run(hello: Hello) -> string {
  baml.json.stringify(hello)
}

function main() -> string {
  run(setup())
}
